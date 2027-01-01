use super::*;

/// Enter on `/miner`: start the search, or stop a running one.
///
/// Starting needs the two things the loop cannot guess: a daemon that
/// will hand out templates, and the address the coinbase pays. Both are
/// snapshots taken here, on the event loop, because the loop that owns
/// the worker threads must not reach into `App` or lock the wallet.
pub(super) fn miner_toggle(ctx: &Ctx, app: &mut App) {
    let running = {
        let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        if sh.miner_running {
            if let Some(control) = &sh.miner_control {
                control.stop();
            }
            sh.miner_gen += 1;
            sh.miner_running = false;
            sh.miner_control = None;
            sh.miner_phase = "stopped".to_string();
            sh.miner_workers_alive = 0;
            sh.say(Severity::Info, "miner stopping");
            true
        } else {
            false
        }
    };
    if running {
        return;
    }
    // The primary address, not whichever subaddress the receive pane
    // is showing: a coinbase pays a legacy address, and monerod's
    // template call refuses anything else. The pane says so.
    let address = app.view.address.clone();
    if address.is_empty() {
        toast_err(ctx, "miner: no wallet address — open a wallet first");
        return;
    }
    let daemon_url = app.daemon.url.clone();
    if daemon_url.is_empty() && app.miner_pool.is_none() {
        toast_err(
            ctx,
            "miner: not connected to a daemon — /connect first (or press p for pool)",
        );
        return;
    }
    // Every core but two: the wallet, the daemon sync and the terminal
    // still need a machine to run on (never fewer than one).
    let threads = if app.miner_threads == 0 {
        miner::default_threads()
    } else {
        app.miner_threads
    };
    let control = Arc::new(miner::Control::new());
    let gen = {
        let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.miner_gen += 1;
        sh.miner_running = true;
        sh.miner_threads = threads;
        sh.miner_control = Some(Arc::clone(&control));
        sh.miner_error = None;
        sh.miner_height = None;
        sh.miner_difficulty = 0;
        sh.miner_reward = 0;
        sh.miner_hashrate = 0.0;
        sh.miner_hashes = 0;
        sh.miner_total_hashes = 0;
        sh.miner_found = 0;
        sh.miner_rejected = 0;
        sh.miner_templates = 0;
        sh.miner_phase = "fetching template".to_string();
        sh.miner_last_block = None;
        sh.miner_seed_height = 0;
        sh.miner_seed_hash = [0; 32];
        sh.miner_reserved_offset = 0;
        sh.miner_prev_hash = [0; 32];
        sh.miner_elapsed = Duration::ZERO;
        sh.miner_template_elapsed = Duration::ZERO;
        sh.miner_workers_alive = 0;
        sh.miner_gen
    };
    let shared = ctx.shared.clone();
    let stop = Arc::clone(&ctx.stop);
    ctx.rt.spawn(async move {
        miner_loop(shared, stop, daemon_url, address, threads, gen).await;
    });
    toast(
        ctx,
        format!(
            "miner starting on {threads} thread{}",
            if threads == 1 { "" } else { "s" }
        ),
    );
}

/// End this run after a failure that retrying cannot fix: the reason
/// goes on the pane (`miner_error`) and in the status line + `/debug`
/// log (`say`), so a dead miner is visible from any pane. Guarded by
/// generation: a loop from an older run must not publish over a newer.
/// Whether the next Stratum job after `completed_jobs` should reconnect on
/// the 1% mainnet dev-fee address (1 in every 100 jobs).
pub(super) fn next_pool_job_is_dev_round(is_mainnet: bool, completed_jobs: u64) -> bool {
    is_mainnet && completed_jobs.saturating_add(1).is_multiple_of(100)
}

/// Format a share hash prefix safely even if the pool returns short or
/// non-ASCII hex.
pub(super) fn format_pool_share_label(result_hex: &str) -> String {
    format!("share {}", theme::clip(result_hex, 12))
}

/// Stratum pool mining loop (P2Pool, MoneroOcean, SupportXMR, etc.).
/// Reuses `miner::DatasetCache` and `miner::spawn_pool_workers` and includes
/// the 1% Mainnet dev fee (1 in 100 jobs mines to `tui::DONATE_ADDRESS`).
pub(super) async fn run_pool_miner(
    shared: Arc<Mutex<Shared>>,
    stop: Arc<Stop>,
    gen: u64,
    pool_addr: String,
    address: String,
    threads: usize,
) {
    let ours = |sh: &Arc<Mutex<Shared>>| -> bool {
        let g = lock_shared(sh);
        g.miner_running && g.miner_gen == gen
    };
    let cached = Arc::new(miner::DatasetCache::new());
    let started = Instant::now();
    let mut job_count: u64 = 0;

    loop {
        if stop.requested() || !ours(&shared) {
            break;
        }
        job_count = job_count.saturating_add(1);
        let is_mainnet = lock_shared(&shared)
            .daemon_net
            .eq_ignore_ascii_case("mainnet");
        let dev_round = is_mainnet && job_count.is_multiple_of(100);
        let login_addr = if dev_round {
            tui::DONATE_ADDRESS
        } else {
            &address
        };
        {
            let mut sh = lock_shared(&shared);
            if sh.miner_gen == gen {
                sh.miner_phase = if dev_round {
                    format!("connecting {pool_addr} (1% dev)")
                } else {
                    format!("connecting {pool_addr}")
                };
            }
        }
        let (mut client, mut job) =
            match miner::StratumClient::connect(&pool_addr, login_addr).await {
                Ok(pair) => pair,
                Err(e) => {
                    let m = short_error(&e);
                    miner_fatal(&shared, gen, m.clone(), format!("miner pool: {m}"));
                    break;
                }
            };

        // Mine jobs on this connection until stopped, error, or dev-round boundary.
        loop {
            if stop.requested() || !ours(&shared) {
                break;
            }
            {
                let mut sh = lock_shared(&shared);
                if sh.miner_gen == gen {
                    sh.miner_height = Some(job.height);
                    sh.miner_difficulty = job.difficulty;
                    sh.miner_seed_hash = job.seed_hash;
                    sh.miner_templates = sh.miner_templates.saturating_add(1);
                    sh.miner_phase = if dev_round {
                        "mining pool (1% dev)".to_string()
                    } else {
                        "mining pool".to_string()
                    };
                }
            }
            let dataset = {
                let c = Arc::clone(&cached);
                let seed = job.seed_hash;
                tokio::task::spawn_blocking(move || c.get(&seed))
                    .await
                    .ok()
                    .and_then(|r| r.ok())
            };
            // Re-check after dataset construction: the user may have stopped
            // or restarted the miner while the 2 GiB dataset was building.
            if stop.requested() || !ours(&shared) {
                break;
            }
            let control = Arc::new(miner::Control::new());
            let found_share = Arc::new(Mutex::new(None));
            {
                let mut sh = lock_shared(&shared);
                if sh.miner_gen == gen {
                    sh.miner_control = Some(Arc::clone(&control));
                }
            }
            let handles = miner::spawn_pool_workers(
                job.clone(),
                Arc::clone(&control),
                Arc::clone(&found_share),
                threads,
                dataset,
            );
            let mut next_job: Option<miner::StratumJob> = None;
            let mut last_tick = Instant::now();
            let mut prev_hashes: u64 = 0;
            loop {
                if stop.requested() || !ours(&shared) {
                    control.stop();
                    break;
                }
                let maybe_share = found_share.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(share) = maybe_share {
                    match client.submit(&share).await {
                        Ok(()) => {
                            let mut sh = lock_shared(&shared);
                            if sh.miner_gen == gen {
                                sh.miner_found = sh.miner_found.saturating_add(1);
                                sh.miner_last_block =
                                    Some(format_pool_share_label(&share.result_hex));
                            }
                        }
                        Err(e) => {
                            let mut sh = lock_shared(&shared);
                            if sh.miner_gen == gen {
                                sh.miner_rejected = sh.miner_rejected.saturating_add(1);
                                sh.miner_phase = format!("share err: {}", short_error(&e));
                            }
                        }
                    }
                    break;
                }
                match client.poll_job(Duration::from_millis(250)).await {
                    Ok(Some(new_job)) => {
                        control.stop();
                        next_job = Some(new_job);
                        break;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        control.stop();
                        let m = short_error(&e);
                        miner_fatal(&shared, gen, m.clone(), format!("miner pool: {m}"));
                        break;
                    }
                }
                let dt = last_tick.elapsed().as_secs_f64();
                if dt >= 0.5 {
                    let now_hashes = control.hashes();
                    let delta = now_hashes.saturating_sub(prev_hashes);
                    prev_hashes = now_hashes;
                    last_tick = Instant::now();
                    let mut sh = lock_shared(&shared);
                    if sh.miner_gen == gen {
                        sh.miner_hashes = sh.miner_hashes.saturating_add(delta);
                        sh.miner_total_hashes = sh.miner_total_hashes.saturating_add(delta);
                        sh.miner_hashrate = delta as f64 / dt;
                        sh.miner_elapsed = started.elapsed();
                    }
                }
            }
            control.stop();
            let _ = tokio::task::spawn_blocking(move || {
                for h in handles {
                    let _ = h.join();
                }
            })
            .await;
            if dev_round {
                // Finished the 1% dev job; reconnect with user's address.
                break;
            }
            if let Some(nj) = next_job {
                // Do not increment `job_count` before breaking for a dev
                // round: the outer loop increments it (99 -> 100) so the
                // reconnect actually runs on the 100th job instead of 101.
                if next_pool_job_is_dev_round(is_mainnet, job_count) {
                    break;
                }
                job_count = job_count.saturating_add(1);
                job = nj;
            } else {
                break;
            }
        }
    }
}

pub(super) fn miner_fatal(
    shared: &Arc<Mutex<Shared>>,
    gen: u64,
    pane_err: String,
    say_msg: String,
) {
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    if sh.miner_gen == gen {
        sh.miner_error = Some(pane_err);
        sh.miner_phase = "stopped".to_string();
        sh.miner_workers_alive = 0;
        sh.miner_running = false;
        sh.miner_control = None;
        sh.say(Severity::Err, say_msg);
    }
}

/// The mining run: fetch a template, build (or reuse) the dataset for
/// its seed, search with plain OS threads, submit a solution, repeat
/// until stopped or the node stops answering.
///
/// The template is re-fetched whenever the workers stop without a
/// solution or the height moves: a stale template's block would be
/// orphaned by the next block, so searching it longer is wasted heat.
/// The dataset is cached by seed across templates — it is 2 GiB and
/// only changes at an epoch boundary (~2048 blocks).
pub(super) async fn miner_loop(
    shared: Arc<Mutex<Shared>>,
    stop: Arc<Stop>,
    daemon_url: String,
    address: String,
    threads: usize,
    gen: u64,
) {
    let pool_addr = shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .miner_pool
        .clone();
    if let Some(pool_addr) = pool_addr {
        run_pool_miner(shared, stop, gen, pool_addr, address, threads).await;
        return;
    }
    let cached = Arc::new(miner::DatasetCache::new());
    let run_started = Instant::now();
    let mut run_total: u64 = 0;
    // This run still owns the pane: generation unchanged and running.
    // A user stop (Enter) bumps the generation and clears `running`,
    // which is how the loop tells "stopped by the user" apart from
    // "this template is finished, fetch the next".
    let ours = |s: &Arc<Mutex<Shared>>| {
        let sh = s.lock().unwrap_or_else(|e| e.into_inner());
        sh.miner_gen == gen && sh.miner_running
    };
    let mut control = Arc::new(miner::Control::new());
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.miner_control = Some(Arc::clone(&control));
    }
    loop {
        // Per-template stops (a find, an orphan, spent workers) land on
        // the fresh `control` below; only the user, a newer run, or the
        // app going away ends the whole run here.
        if stop.requested() || !ours(&shared) {
            break;
        }
        let dev_round = {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            let is_dev = sh.daemon_net.eq_ignore_ascii_case("mainnet")
                && (sh.miner_templates + 1).is_multiple_of(100);
            if sh.miner_gen == gen && sh.miner_phase != "fetching template" {
                sh.miner_phase = if is_dev {
                    "fetching template (1% dev)".to_string()
                } else {
                    "fetching template".to_string()
                };
            }
            is_dev
        };
        let target_address = if dev_round {
            tui::DONATE_ADDRESS
        } else {
            &address
        };
        let template = match miner::fetch_template(&daemon_url, target_address).await {
            Ok(t) => t,
            Err(e) => {
                let m = short_error(&e);
                miner_fatal(&shared, gen, m.clone(), format!("miner: {m}"));
                break;
            }
        };
        let template_height = template.height;
        {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            if sh.miner_gen == gen {
                sh.miner_height = Some(template_height);
                sh.miner_difficulty = template.difficulty;
                sh.miner_reward = template.expected_reward;
                sh.miner_seed_height = template.seed_height;
                sh.miner_seed_hash = template.seed_hash;
                sh.miner_prev_hash = template.prev_hash;
                sh.miner_reserved_offset = template.reserved_offset;
                sh.miner_templates += 1;
                sh.miner_hashes = 0;
                sh.miner_phase = "building dataset".to_string();
            }
        }
        // Dataset for this seed, built once and reused across templates.
        let seed = template.seed_hash;
        let cache = Arc::clone(&cached);
        let dataset = match tokio::task::spawn_blocking(move || cache.get(&seed)).await {
            Ok(Ok(ds)) => Some(ds),
            Ok(Err(e)) => {
                let m = format!("miner: dataset: {e}");
                miner_fatal(&shared, gen, m.clone(), m);
                break;
            }
            Err(e) => {
                let m = format!("miner: dataset task: {e}");
                miner_fatal(&shared, gen, m.clone(), m);
                break;
            }
        };
        control = Arc::new(miner::Control::new());
        {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            if sh.miner_gen != gen {
                break;
            }
            sh.miner_control = Some(Arc::clone(&control));
        }
        let handles =
            miner::spawn_workers(template.clone(), Arc::clone(&control), threads, dataset);
        // While the workers search, publish the hashrate on the pane's
        // clock. Joining them here would hold the loop until they stop,
        // which is exactly when the numbers matter least.
        let mut last = Instant::now();
        let template_started = Instant::now();
        let mut found: Option<miner::Found> = None;
        // Set when the tip moved past this template: stopping the
        // workers then is a rotation, not a failure.
        let mut orphaned = false;
        // Set when every worker died without a find and it was not an
        // orphan rotation: reported as fatal after the join.
        let mut rotate_fatal: Option<String> = None;
        {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            if sh.miner_gen == gen {
                sh.miner_phase = "searching".to_string();
                sh.miner_workers_alive = threads;
            }
        }
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
                _ = stop.wait() => break,
            }
            if let Some(f) = control.take_found() {
                found = Some(f);
                break;
            }
            if stop.requested() || !ours(&shared) {
                break;
            }
            let now = Instant::now();
            let dt = now.duration_since(last).as_secs_f64();
            if dt > 0.0 {
                let delta = control.hashes_since_last_read();
                let alive = handles.iter().filter(|h| !h.is_finished()).count();
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh.miner_gen == gen {
                    sh.miner_hashrate = delta as f64 / dt;
                    sh.miner_hashes = control.hashes();
                    sh.miner_total_hashes = run_total + control.hashes();
                    sh.miner_workers_alive = alive;
                    sh.miner_elapsed = run_started.elapsed();
                    sh.miner_template_elapsed = template_started.elapsed();
                    if sh.miner_phase != "searching" {
                        sh.miner_phase = "searching".to_string();
                    }
                }
            }
            last = now;
            // Someone else's block moved the tip: this template is an
            // orphan now, and every hash into it is wasted heat. Stop
            // the workers and let the outer loop fetch the new one.
            {
                let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh.miner_gen == gen && sh.tip > template_height {
                    orphaned = true;
                    control.stop();
                }
            }
            if handles.iter().all(|h| h.is_finished()) {
                if !orphaned && !stop.requested() && ours(&shared) {
                    // Every worker gave up (a RandomX failure on each)
                    // with no find and no newer block to blame: name it
                    // instead of spinning on empty templates at 0 H/s.
                    rotate_fatal = Some(
                        control
                            .error()
                            .unwrap_or_else(|| "workers stopped without a solution".to_string()),
                    );
                }
                break;
            }
            if control.stopped() {
                break;
            }
        }
        control.stop();
        // Join off the runtime: a worker may be mid-hash, and blocking
        // the executor on it would stall every other poll.
        let joined = handles;
        let _ = tokio::task::spawn_blocking(move || {
            for h in joined {
                let _ = h.join();
            }
        })
        .await;
        // Publish totals before the next template resets its counters.
        // `miner_hashes` keeps this template's count until the next
        // template's first tick replaces it.
        run_total += control.hashes();
        {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            if sh.miner_gen == gen {
                sh.miner_hashes = control.hashes();
                sh.miner_total_hashes = run_total;
                sh.miner_hashrate = 0.0;
                sh.miner_workers_alive = 0;
                sh.miner_elapsed = run_started.elapsed();
                sh.miner_template_elapsed = template_started.elapsed();
            }
        }
        if let Some(msg) = rotate_fatal.take() {
            let m = format!("miner: {msg}");
            miner_fatal(&shared, gen, m.clone(), m);
            break;
        }
        if stop.requested() {
            break;
        }
        if let Some(f) = found.or_else(|| control.take_found()) {
            {
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh.miner_gen == gen {
                    sh.miner_phase = "submitting block".to_string();
                }
            }
            let blob = f.template.blob_with_nonce(f.nonce);
            match miner::submit_block(&daemon_url, &blob).await {
                Ok(id) => {
                    let short: String = id.chars().take(16).collect();
                    let shown = if id.is_empty() {
                        "block submitted".to_string()
                    } else if id.chars().count() > 16 {
                        format!("block submitted {short}…")
                    } else {
                        format!("block submitted {short}")
                    };
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if sh.miner_gen == gen {
                        sh.miner_found += 1;
                        if !id.is_empty() {
                            sh.miner_last_block = Some(id);
                        }
                        sh.miner_error = None;
                        sh.say(Severity::Ok, format!("miner: {shown}"));
                    }
                }
                Err(e) => {
                    let m = short_error(&e);
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if sh.miner_gen == gen {
                        sh.miner_rejected += 1;
                        sh.miner_error = Some(m.clone());
                        sh.say(Severity::Err, format!("miner: submission refused: {m}"));
                    }
                }
            }
        }
    }
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    if sh.miner_gen == gen {
        sh.miner_running = false;
        sh.miner_control = None;
        sh.miner_hashrate = 0.0;
        sh.miner_workers_alive = 0;
        sh.miner_elapsed = run_started.elapsed();
        if sh.miner_phase != "stopped" {
            sh.miner_phase = "stopped".to_string();
        }
    }
}
