use super::*;

/// Start the scan task, and watch it.
///
/// A panicking task is completely silent: the wallet keeps its balance,
/// the tip heartbeat keeps the height moving, and nothing ever scans
/// again. That looks exactly like a sync that has stalled, so say which
/// it is instead of leaving a frozen cursor to be explained.
pub(super) fn spawn_scan(
    shared: &Arc<Mutex<Shared>>,
    lanes: FetchLanes,
    url: &str,
    gen: u64,
    stop: &Arc<Stop>,
) {
    let scan = tokio::spawn(scan_loop(
        shared.clone(),
        lanes,
        url.to_string(),
        gen,
        Arc::clone(stop),
    ));
    let watched = shared.clone();
    tokio::spawn(async move {
        if scan.await.is_err() {
            watched.lock().unwrap_or_else(|e| e.into_inner()).say(
                Severity::Err,
                "scan task stopped — /connect to restart syncing",
            );
        }
    });
}

pub(super) async fn scan_loop(
    shared: Arc<Mutex<Shared>>,
    mut lanes: FetchLanes,
    url: String,
    gen: u64,
    stop: Arc<Stop>,
) {
    let mut since_save = 0u64;
    let mut saved_at = Instant::now();
    // Reconciliation is a few RPCs per pending row. A row in the pool is
    // expected to stay there for a while, so asking on every pass would
    // spend the node's time to learn nothing.
    let mut pending_checked = Instant::now() - Duration::from_secs(60);
    let is_current = |shared: &Arc<Mutex<Shared>>, wallet: &Arc<tokio::sync::Mutex<OpenWallet>>| {
        let sh = lock_shared(shared);
        sh.gen == gen
            && sh
                .wallet
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, wallet))
    };
    loop {
        if stop.requested() {
            return;
        }
        let wallet = {
            let sh = lock_shared(&shared);
            if sh.gen != gen {
                return; // superseded
            }
            sh.wallet.clone()
        };
        let Some(wallet) = wallet else { return };
        // Entries recorded before block times were kept have none. Fetch
        // a few per pass, without holding the wallet lock over the
        // network — `refresh_view` takes that lock every frame.
        let need = {
            let w = wallet.lock().await;
            w.heights_needing_time(wallet::TIME_BACKFILL_MAX)
        };
        if !need.is_empty() {
            let mut times = Vec::with_capacity(need.len());
            for height in need {
                if stop.requested() || !is_current(&shared, &wallet) {
                    return;
                }
                // Qualified: the unvalidated interface has a method of the
                // same name, and the validated one is the one to trust.
                match monero_wallet::interface::ProvidesBlockchain::block_by_number(
                    lanes.primary(),
                    height as usize,
                )
                .await
                {
                    Ok(block) => times.push((height, block.header.timestamp)),
                    // A node that cannot serve a block is not a reason to
                    // stop scanning; the next pass tries again.
                    Err(_) => break,
                }
            }
            if !times.is_empty() {
                if !is_current(&shared, &wallet) {
                    return;
                }
                let mut w = wallet.lock().await;
                if !is_current(&shared, &wallet) {
                    return;
                }
                if w.apply_times(&times) > 0 {
                    let _ = save(&w);
                }
            }
        }
        // Outgoing rows from an older file have the fee counted in the
        // amount. A few transactions per pass, fetched outside the lock,
        // split it back out so the history corrects itself as it syncs.
        let need_fees = {
            let w = wallet.lock().await;
            w.outgoing_needing_fee(wallet::FEE_BACKFILL_MAX)
        };
        let mut fees_repaired = 0;
        if !need_fees.is_empty() {
            if let Ok(fees) = wallet::fetch_fees(lanes.primary(), &need_fees).await {
                if !fees.is_empty() {
                    if !is_current(&shared, &wallet) {
                        return;
                    }
                    let mut w = wallet.lock().await;
                    if !is_current(&shared, &wallet) {
                        return;
                    }
                    fees_repaired = w.apply_fees(&fees);
                    if fees_repaired > 0 {
                        let _ = save(&w);
                    }
                }
            }
        }
        // Rows from an old file can name the transaction that funded the
        // spent output instead of the one that spent it. The block the row
        // was seen in is the only place the real spend appears; fetch it
        // with no lock held, then rewrite the rows.
        let need_blocks = {
            let w = wallet.lock().await;
            w.outgoing_repair_heights(wallet::OUTGOING_REPAIR_MAX)
        };
        if !need_blocks.is_empty() {
            let mut blocks = Vec::with_capacity(need_blocks.len());
            for height in need_blocks {
                if stop.requested() || !is_current(&shared, &wallet) {
                    return;
                }
                match wallet::fetch_block_spends(lanes.primary(), height).await {
                    Ok(spends) => blocks.push((height, spends)),
                    Err(_) => break,
                }
            }
            if !blocks.is_empty() {
                if !is_current(&shared, &wallet) {
                    return;
                }
                let mut w = wallet.lock().await;
                if !is_current(&shared, &wallet) {
                    return;
                }
                if w.apply_outgoing_repairs(&blocks) > 0 {
                    let _ = save(&w);
                }
            }
        }
        // A send that has not been mined and is no longer in a pool is
        // gone, not pending: remove its row and unlock inputs the chain
        // still says are unspent. Network calls happen without the lock.
        let pending = {
            let w = wallet.lock().await;
            w.pending_outgoing()
        };
        if !pending.is_empty() && pending_checked.elapsed() >= Duration::from_secs(60) {
            pending_checked = Instant::now();
            if let Ok(outcomes) = wallet::check_pending_outgoing(&url, &pending).await {
                if !is_current(&shared, &wallet) {
                    return;
                }
                let mut w = wallet.lock().await;
                if !is_current(&shared, &wallet) {
                    return;
                }
                if w.settle_pending(&outcomes) > 0 {
                    let _ = save(&w);
                }
            }
        }
        let tip = {
            let sh = lock_shared(&shared);
            if sh.gen != gen {
                return;
            }
            sh.tip
        };
        let pending = {
            let w = wallet.lock().await;
            !w.start_hint.is_empty() || w.start_at_tip
        };
        if pending {
            // A date or txid restore has no height yet and only the chain
            // can supply one. Scanning from 0 here would quietly claim the
            // whole chain, so ask (again, if connect_daemon could not) and
            // keep waiting instead of guessing.
            if resolve_restore_hint(&shared, &url, tip).await.is_none() {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                    _ = stop.wait() => return,
                }
                continue;
            }
        }
        // Fetch first, with no wallet lock held: the network is where a
        // batch spends its time, and holding the lock across it froze the
        // percentage on screen (refresh_view can only read with try_lock)
        // and made a quit wait for the whole batch. Only the CPU half,
        // `apply_batch`, takes the lock — and only for a moment.
        let plan = {
            let w = wallet.lock().await;
            next_batch(&w, tip, SCAN_BATCH)
        };
        // A quit must not wait for the network: the batch is abandoned
        // rather than applied, and the checkpoint the loop keeps makes
        // that cost at most `SAVE_EVERY`.
        let fetch_started = Instant::now();
        let fetched = tokio::select! {
            got = fetch_batch(&lanes, plan, tip) => match got {
                Ok(fetched) => fetched,
                Err(e) => {
                    if !is_current(&shared, &wallet) {
                        return;
                    }
                    let fetch_ms = fetch_started.elapsed().as_millis();
                    // A refused bulk download is not a dead node. Remember
                    // it before the rebuild, which keeps the flag, and
                    // retry at once on fresh sockets via per-block JSON.
                    // Any other failure still waits: hammering a node that
                    // just reset is how a sync gets itself banned.
                    let gave_up = wallet::bulk_gave_up(&e);
                    if gave_up {
                        lanes.abandon_bulk();
                    }
                    lanes.rebuild(&url, FETCH_LANES - 1).await;
                    {
                        let mut sh = lock_shared(&shared);
                        if sh.gen != gen {
                            return;
                        }
                        sh.scan_stats = format!(
                            "fetch failed after {fetch_ms}ms — lanes rebuilt ({})",
                            lanes.count()
                        );
                        if gave_up {
                            sh.say(
                                Severity::Info,
                                "bulk download stalled — scanning per block",
                            );
                        } else {
                            sh.say(Severity::Err, format!("scan: {e}"));
                        }
                    }
                    if !gave_up {
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                            _ = stop.wait() => return,
                        }
                    }
                    continue;
                }
            },
            _ = stop.wait() => return,
        };
        let fetch_ms = fetch_started.elapsed().as_millis();

        if !is_current(&shared, &wallet) {
            return;
        }
        let apply_started = Instant::now();
        let mut lock_ms = 0u128;
        let mut was_partial = false;
        let mut new_outputs = 0usize;
        let mut new_amount = 0u64;
        let step_from = plan.from;
        let mut step_to = plan.from;
        let mut widened = false;
        let mut complete = false;
        let mut stale = false;
        let mut failed: Option<String> = None;
        let mut remaining = fetched.blocks;
        let mut first = true;
        while first || !remaining.is_empty() {
            let take = remaining.len().min(APPLY_CHUNK);
            let had_blocks = !remaining.is_empty();
            let chunk: Vec<_> = remaining.drain(..take).collect();
            let expected_from = step_to;
            let lock_asked = Instant::now();
            let mut w = wallet.lock().await;
            lock_ms += lock_asked.elapsed().as_millis();
            if !is_current(&shared, &wallet) {
                return;
            }
            if first {
                was_partial = w.is_partial();
                first = false;
            }
            let chunk_plan = if had_blocks {
                let p = next_batch(&w, tip, take as u64);
                // The cursor moved between slices (a /rescan, or a widening
                // that rewound the scan): the blocks still in hand belong to
                // the old cursor, so drop them and plan again.
                if p.epoch != plan.epoch || p.from != expected_from {
                    stale = true;
                    break;
                }
                p
            } else {
                plan
            };
            let chunk_fetched = FetchedBatch {
                to: expected_from + take as u64,
                blocks: chunk,
            };
            match apply_batch(&mut w, chunk_plan, chunk_fetched, tip) {
                Ok(step) => {
                    new_outputs += step.new_outputs;
                    new_amount += step.new_amount;
                    step_to = step.to;
                    widened |= step.widened;
                    complete = step.complete;
                    if step.stale {
                        stale = true;
                        break;
                    }
                    if step.widened {
                        // The blocks still in hand were read without the
                        // wider subaddress keys; re-plan from the rewound
                        // cursor.
                        break;
                    }
                }
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = failed {
            {
                let mut sh = lock_shared(&shared);
                if sh.gen != gen {
                    return;
                }
                sh.say(Severity::Err, format!("scan: {e}"));
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                _ = stop.wait() => return,
            }
            continue;
        }
        if stale {
            // A /rescan moved the cursor after this batch was planned;
            // its blocks belong to the old cursor. Plan again.
            continue;
        }
        // Split by phase on purpose: a batch that is all fetch and little
        // apply is a node/latency problem, the reverse is our scanning.
        // `/debug` shows this so a slow sync can be diagnosed without
        // guessing, or a profiler.
        let apply_ms = apply_started.elapsed().as_millis();
        let blocks = step_to.saturating_sub(step_from);
        let took_ms = fetch_started.elapsed().as_millis().max(1);
        let via = if lanes.uses_bulk() {
            "bulk"
        } else {
            "per-block"
        };
        let stats = format!(
            "{blocks} blk · {via} · fetch {fetch_ms}ms · apply {apply_ms}ms · wait {lock_ms}ms · {:.0} blk/s · {} lanes",
            blocks as f64 * 1000.0 / took_ms as f64,
            lanes.count()
        );
        if step_to > step_from {
            since_save += step_to - step_from;
        }
        // A checkpoint on the clock as well as on the block count: a kill
        // or a lost terminal should cost a minute of scanning, not two
        // thousand blocks.
        let w = wallet.lock().await;
        if !is_current(&shared, &wallet) {
            return;
        }
        if since_save >= 2000 || saved_at.elapsed() >= SAVE_EVERY {
            since_save = 0;
            saved_at = Instant::now();
            if is_current(&shared, &wallet) {
                let _ = save(&w);
            }
        }
        let scanned = w.scanned;
        let (done, total) = w.scan_progress(tip);
        let partial = w.is_partial();
        drop(w);
        // The batch's blocks just became garbage. Return those pages now
        // rather than letting the arena hold them until the next batch.
        xmrtui_core::trim_heap();
        {
            let mut sh = lock_shared(&shared);
            if sh.gen != gen {
                return;
            }
            sh.scan_stats = stats;
            // A payment found after the backfill is news; the same output
            // during it is history, and announcing a restore as "you were
            // paid" would be a lie every restart.
            if new_outputs > 0 && !was_partial && !partial {
                sh.paid = Some((new_amount, Instant::now()));
            }
            if widened {
                // The batch found a payment on the edge of the scanned
                // range, so the range grew and the cursor went back: say
                // why the percentage dropped.
                sh.say(
                    Severity::Info,
                    format!(
                        "subaddress range widened — re-reading from {}",
                        theme::num(scanned)
                    ),
                );
            } else if was_partial && !partial {
                // The number stops moving here: old outputs are
                // in, and spends of them can be matched at last.
                sh.say(
                    Severity::Ok,
                    format!(
                        "backfill complete — balance final at {}",
                        theme::num(scanned)
                    ),
                );
            } else if new_outputs > 0 || step_to > step_from {
                let mut notice = match plan.phase {
                    ScanPhase::Recent => format!("scanning recent — {}", theme::num(step_to)),
                    _ => format!("scanned {}", theme::num(scanned)),
                };
                if partial && total > 0 {
                    let _ = write!(notice, " ({}% of chain)", done * 100 / total);
                }
                if new_outputs > 0 {
                    let _ = write!(notice, " (+{} outputs)", new_outputs);
                }
                sh.say(Severity::Info, notice);
            }
        }
        if complete {
            // The tip used for this batch may be old by the time the
            // wallet catches up. Re-read it before calling the wallet
            // synced: `scanned > tip` against a stale tip is exactly how
            // the screen ends up saying "up to date" with an old balance.
            match refresh_tip(&shared, gen, &mut lanes, &url).await {
                Some(t) if t > tip => continue, // scan the new blocks now
                _ => {}
            }
            // Repairing an old history is still work: keep going rather
            // than sitting out the caught-up pause between batches.
            if fees_repaired > 0 {
                continue;
            }
            // Caught up: nothing to do until a new block lands.
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                _ = stop.wait() => return,
            }
        } else if step_to <= step_from {
            // Nothing moved: the node's tip is behind the window
            // (a lagging or pruned daemon). Do not spin on it, but do
            // pick up a tip that has moved before sleeping.
            match refresh_tip(&shared, gen, &mut lanes, &url).await {
                Some(t) if t > tip => continue,
                _ => {}
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                _ = stop.wait() => return,
            }
        } else {
            // The pass that just finished held the wallet lock for its
            // scan: one draw tick of air so `refresh_view` can copy the
            // new balance before the next batch takes it again.
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(120)) => {}
                _ = stop.wait() => return,
            }
        }
    }
}

/// A node that drops an idle keep-alive channel makes the next read fail
/// with hyper's "ChannelClosed" error. The node is still up: a second
/// read opens a fresh connection, so this is retried, not reported.
pub(super) fn stale_channel(e: &str) -> bool {
    let e = e.to_ascii_lowercase();
    e.contains("channelclosed") || e.contains("channel closed")
}

/// Re-read the node tip after a pass finishes.
///
/// The tip is the yardstick every "synced" claim uses, so it has to be
/// current before the UI is allowed to make one. A failure is recorded
/// on the daemon status rather than ignored: staying quiet here means
/// the screen keeps saying "up to date" for a node it can no longer
/// reach. The lane set is rebuilt so the next attempt is not stuck on
/// dead sockets, and a later successful check clears the failure.
pub(super) async fn refresh_tip(
    shared: &Arc<Mutex<Shared>>,
    gen: u64,
    lanes: &mut FetchLanes,
    url: &str,
) -> Option<u64> {
    use monero_wallet::interface::ProvidesBlockchainMeta;
    let mut read = tokio::time::timeout(TIP_WAIT, lanes.primary().latest_block_number()).await;
    if let Ok(Err(e)) = &read {
        if stale_channel(&e.to_string()) {
            read = tokio::time::timeout(TIP_WAIT, lanes.primary().latest_block_number()).await;
        }
    }
    let why = match read {
        Ok(Ok(t)) => {
            let t = t as u64;
            let mut sh = lock_shared(shared);
            if sh.gen != gen {
                return None;
            }
            sh.set_tip(t);
            if sh.daemon_status == daemon::ConnStatus::Failed {
                sh.daemon_status = daemon::ConnStatus::Ready;
                sh.daemon_error.clear();
            }
            return Some(t);
        }
        Ok(Err(e)) => short_error(&e.to_string()),
        Err(_) => "tip check timed out".to_string(),
    };
    {
        let mut sh = lock_shared(shared);
        if sh.gen != gen {
            return None;
        }
        sh.daemon_status = daemon::ConnStatus::Failed;
        sh.daemon_error = why.clone();
        sh.say(Severity::Err, format!("tip check: {why}"));
    }
    lanes.rebuild(url, FETCH_LANES - 1).await;
    None
}

/// Curated-list index for a stored network name. Anything unrecognized
/// reads mainnet, matching [`nodes::for_network_idx`].
pub(super) fn network_idx_of(name: &str) -> usize {
    match name.to_ascii_lowercase().as_str() {
        "stagenet" => 1,
        "testnet" => 2,
        _ => 0,
    }
}

pub(super) fn same_node(a: &str, b: &str) -> bool {
    a.trim_end_matches('/')
        .eq_ignore_ascii_case(b.trim_end_matches('/'))
}

/// Whether a daemon URL points at this machine. A local node has its own
/// lifecycle and was chosen for privacy, so failover neither leaves one
/// for a public node nor replaces a remote with one.
pub(super) fn loopback_url(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = match host.strip_prefix('[') {
        Some(inner) => inner.split(']').next().unwrap_or(inner),
        None => host.split(':').next().unwrap_or(host),
    };
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// The curated nodes worth trying after `dead` stopped answering, best
/// first: a node whose last probe answered (fastest first), then one never
/// measured, then one whose probe failed. `.onion` rows are skipped while
/// Tor is off, only `.onion` rows are allowed in `tor::Mode::Only`, and
/// nothing on this machine is ever a candidate.
pub(super) fn failover_candidates(
    sh: &Shared,
    dead: &str,
    net: &str,
    local: &str,
    tor_mode: tor::Mode,
) -> Vec<String> {
    let idx = network_idx_of(net);
    let mut ranked: Vec<(u8, u64, String)> = nodes::for_network_idx(idx)
        .iter()
        .map(|r| r.url())
        .filter(|url| !same_node(url, dead))
        .filter(|url| !same_node(url, local) && !loopback_url(url))
        .filter(|url| match tor_mode {
            tor::Mode::Off => !tor::is_onion(url),
            tor::Mode::On => true,
            tor::Mode::Only => tor::is_onion(url),
        })
        .map(
            |url| match sh.node_health.iter().find(|h| same_node(&h.url, &url)) {
                Some(h) if h.error.is_empty() => (0, h.ms, url),
                Some(_) => (2, u64::MAX, url),
                None => (1, u64::MAX, url),
            },
        )
        .collect();
    ranked.sort_by_key(|(rank, ms, _)| (*rank, *ms));
    ranked.into_iter().map(|(_, _, url)| url).collect()
}

/// Replace a node that stopped answering with the next curated one.
///
/// Only the tip heartbeat calls this, and only once per outage: a list of
/// dead nodes must not be re-dialled every 30 seconds. The switch is
/// announced — a node change is visible, not silent.
pub(super) async fn try_failover(
    shared: &Arc<Mutex<Shared>>,
    gen: u64,
    stop: &Arc<Stop>,
    dead: &str,
    net: &str,
) {
    if loopback_url(dead) {
        return;
    }
    let local = local::rpc_url(net);
    let tor_mode = tor::mode();
    let candidates = {
        let sh = lock_shared(shared);
        if sh.gen != gen || !sh.failover {
            return;
        }
        failover_candidates(&sh, dead, net, &local, tor_mode)
    };
    if candidates.is_empty() {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        if sh.gen == gen {
            sh.say(
                Severity::Err,
                format!(
                    "{dead} is down — no other {} node to try",
                    nodes::name(network_idx_of(net))
                ),
            );
        }
        return;
    }
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        if sh.gen != gen || !sh.failover {
            return;
        }
        sh.daemon_status = daemon::ConnStatus::Connecting;
        sh.say(
            Severity::Info,
            format!("{dead} is down — trying another node…"),
        );
    }
    for url in candidates.into_iter().take(FAILOVER_ATTEMPTS) {
        if stop.requested() {
            return;
        }
        let wait = if tor::is_onion(&url) {
            ONION_PROBE_WAIT
        } else {
            FAILOVER_WAIT
        };
        let started = Instant::now();
        let Ok(daemon) = xmrtui_core::session::Session::connect_with_timeout(&url, wait).await
        else {
            continue;
        };
        use monero_wallet::interface::ProvidesBlockchainMeta;
        let tip = match tokio::time::timeout(wait, daemon.latest_block_number()).await {
            Ok(Ok(tip)) => tip as u64,
            _ => continue,
        };
        {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            if sh.gen != gen {
                return;
            }
            if !sh.failover {
                sh.daemon_status = daemon::ConnStatus::Failed;
                return;
            }
        }
        install_daemon(
            shared,
            daemon,
            &url,
            net,
            tip,
            started,
            format!("failed over to {url}, tip {tip}"),
            stop,
        )
        .await;
        return;
    }
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    if sh.gen == gen {
        sh.daemon_status = daemon::ConnStatus::Failed;
        sh.say(
            Severity::Err,
            format!(
                "{dead} is down — no other {} node answered",
                nodes::name(network_idx_of(net))
            ),
        );
    }
}

/// Re-read the node's height on its own clock.
///
/// `scan_loop` refreshes the tip when it reaches the end of a pass, which
/// is the right moment to know whether new blocks exist — but that makes
/// the tip a side effect of scanning. A wallet that is caught up sleeps
/// between passes, a fetch can stall for minutes, and a scan task that
/// stops for any reason takes the height with it. A frozen tip is not
/// just a stale number: `scanned > tip` stays true against it, so the
/// screen goes on claiming to be at the chain head hours after it was.
/// This loop owns the tip instead, with its own bounded read, so the
/// footer keeps advancing whenever a node answers.
// Boxed so its `Send` is a fact at the spawn site: failover awaits
// `install_daemon`, which restarts this loop, and an opaque async fn
// makes that auto-trait check circular.
pub(super) fn tip_heartbeat(
    shared: Arc<Mutex<Shared>>,
    gen: u64,
    stop: Arc<Stop>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move {
        use monero_wallet::interface::ProvidesBlockchainMeta;
        // One failover per outage: retrying the candidate list every poll
        // would hammer dead nodes behind a screen that already said why.
        let mut tried_failover = false;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(TIP_POLL) => {}
                _ = stop.wait() => return,
            }
            let daemon = {
                let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh.gen != gen || stop.requested() {
                    return; // a newer connection owns the tip now
                }
                sh.daemon.clone()
            };
            let Some(daemon) = daemon else { return };
            let mut read = tokio::time::timeout(TIP_WAIT, daemon.latest_block_number()).await;
            if let Ok(Err(e)) = &read {
                if stale_channel(&e.to_string()) {
                    read = tokio::time::timeout(TIP_WAIT, daemon.latest_block_number()).await;
                }
            }
            let failover = {
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh.gen != gen {
                    return;
                }
                let mut failover = None;
                match read {
                    Ok(Ok(t)) => {
                        sh.set_tip(t as u64);
                        if sh.daemon_status == daemon::ConnStatus::Failed {
                            sh.daemon_status = daemon::ConnStatus::Ready;
                            sh.daemon_error.clear();
                        }
                        tried_failover = false;
                    }
                    // One notice per outage, not one every 30 seconds: the title
                    // bar goes red and stays red until a read succeeds.
                    Ok(Err(e)) => {
                        let why = short_error(&e.to_string());
                        if sh.daemon_status != daemon::ConnStatus::Failed {
                            sh.say(Severity::Err, format!("tip check: {why}"));
                        }
                        sh.daemon_status = daemon::ConnStatus::Failed;
                        sh.daemon_error = why;
                        if sh.failover && !tried_failover {
                            failover = Some((sh.daemon_url.clone(), sh.daemon_net.clone()));
                        }
                        tried_failover = true;
                    }
                    Err(_) => {
                        if sh.daemon_status != daemon::ConnStatus::Failed {
                            sh.say(Severity::Err, "tip check timed out");
                        }
                        sh.daemon_status = daemon::ConnStatus::Failed;
                        sh.daemon_error = "tip check timed out".to_string();
                        if sh.failover && !tried_failover {
                            failover = Some((sh.daemon_url.clone(), sh.daemon_net.clone()));
                        }
                        tried_failover = true;
                    }
                }
                failover
            };
            if let Some((dead, net)) = failover {
                try_failover(&shared, gen, &stop, &dead, &net).await;
                // A replacement bumps the generation and owns the tip now.
                if shared.lock().unwrap_or_else(|e| e.into_inner()).gen != gen {
                    return;
                }
            }
        }
    })
}

// --- send ---------------------------------------------------------------

pub(super) fn resolve_openalias_async(
    ctx: &Ctx,
    app: &mut App,
    alias: String,
    row: Option<usize>,
    network: monero_address::Network,
) {
    app.note(Severity::Info, format!("resolving OpenAlias {alias}…"));
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        match xmrtui_core::openalias::resolve(&alias).await {
            Ok(rec) => {
                if MoneroAddress::from_str(network, &rec.address).is_err() {
                    lock_shared(&shared).say(
                        Severity::Err,
                        format!("OpenAlias {alias} resolved to an address for another network"),
                    );
                    return;
                }
                let who = rec
                    .recipient_name
                    .as_deref()
                    .map(|n| format!(" ({n})"))
                    .unwrap_or_default();
                let sec = if rec.dnssec_verified {
                    " [DNSSEC]"
                } else {
                    " [no DNSSEC]"
                };
                let msg = format!("resolved {alias}{who}{sec} — press enter to review");
                let mut sh = lock_shared(&shared);
                sh.resolved_openalias = Some(ResolvedOpenAlias {
                    alias,
                    row,
                    address: rec.address,
                    msg,
                });
            }
            Err(e) => {
                lock_shared(&shared).say(Severity::Err, format!("OpenAlias: {e}"));
            }
        }
    });
}

/// Report a send quote/broadcast failure on the next frame as an in-pane
/// note as well as the footer notice. The note stays until the send form
/// changes or is retried, so a failure is never just a six-second flash
/// the scan can overwrite.
pub(super) fn send_failed(shared: &Arc<Mutex<Shared>>, msg: impl Into<String>) {
    let msg = msg.into();
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    sh.send_error = Some(msg.clone());
    sh.say(Severity::Err, msg);
}
