use super::*;

/// Start (or reuse) the local Cuprate node.
///
/// `connect_now` dials its RPC as soon as it answers. Otherwise the wallet
/// stays on whatever node it is using and [`local_catch_up`] switches once
/// the local tip matches: a fresh mainnet node is syncing for days, and it
/// must not replace a working connection before it can serve blocks.
pub(super) fn launch_local(ctx: &Ctx, network: String, connect_now: bool) {
    let shared = ctx.shared.clone();
    let stop = Arc::clone(&ctx.stop);
    // A second start while the child is alive is a reconnect, not another
    // process: its RPC port can only be bound once.
    let (existing, starting) = {
        let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        (
            sh.local.as_ref().map(|node| node.rpc_url.clone()),
            sh.local_starting,
        )
    };
    if starting {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        if connect_now {
            sh.local_connect_now = true;
        }
        sh.say(Severity::Info, "local node is still starting…");
        return;
    }
    let url = local::rpc_url(&network);
    if let Some(running) = existing {
        // One child at a time: a second one would fight for the same RPC
        // port, and a node for another network has to be stopped first.
        if running != url {
            ctx.shared.lock().unwrap_or_else(|e| e.into_inner()).say(
                Severity::Err,
                format!("a node is already running on {running} — stop it first (x on /local)"),
            );
            return;
        }
        if connect_now {
            ctx.rt
                .spawn(connect_daemon_inner(shared, running, network, stop));
        } else {
            ctx.rt.spawn(local_catch_up(shared, running, network, stop));
        }
        return;
    }
    // A node is already answering — a systemd service, or one started by
    // hand. A child could not bind the port, so dial what is there. This is
    // a TCP probe on the event loop, not a `systemctl` call.
    if local::rpc_answers(&url) {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.say(
            Severity::Info,
            "local node is already running — connecting to it",
        );
        drop(sh);
        ctx.rt
            .spawn(connect_daemon_inner(shared, url, network, stop));
        return;
    }
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.daemon_error.clear();
        sh.local_starting = true;
        sh.local_connect_now = connect_now;
        // A first mainnet sync is the one worth warning about; the other
        // networks are small enough that the size would be noise.
        let cost = if network.eq_ignore_ascii_case("mainnet") {
            ", ~200–300 GB"
        } else {
            ""
        };
        sh.say(
            Severity::Info,
            format!("starting local cuprate ({network}{cost})…"),
        );
        if connect_now {
            sh.daemon_url = url.clone();
            sh.daemon_status = daemon::ConnStatus::Connecting;
        }
    }
    // A child is about to start: this is the choice that makes the local
    // node preferred at every later unlock.
    mark_local_used();
    ctx.rt.spawn(async move {
        match local::launch(&network).await {
            Ok(node) => {
                let url = node.rpc_url.clone();
                let (immediate, cancelled) = {
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    sh.local_starting = false;
                    let immediate = sh.local_connect_now;
                    sh.local_connect_now = false;
                    let cancelled = std::mem::take(&mut sh.local_cancel);
                    if !cancelled {
                        // A new child starts with no height and no error of
                        // its own: the last one's numbers are not about it.
                        sh.local_tip = None;
                        sh.local_error = None;
                        sh.local_info = None;
                        sh.local_rate = 0.0;
                        sh.local_log.clear();
                        sh.local = Some(node);
                    }
                    (immediate, cancelled)
                };
                if cancelled {
                    // `node` was dropped above, which SIGTERMs it: a stop
                    // pressed during the startup wait still stops it.
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if immediate {
                        sh.daemon_status = daemon::ConnStatus::Failed;
                        sh.daemon_error = "local node stopped".to_string();
                    }
                    sh.say(Severity::Info, "local node stopped — its chain is kept");
                    return;
                }
                // The pane reports the child on its own clock; the wallet's
                // tip cannot stand in for it while the wallet is elsewhere.
                tokio::spawn(local_poll(
                    shared.clone(),
                    url.clone(),
                    network.clone(),
                    stop.clone(),
                    LocalSource::Child,
                ));
                if immediate {
                    connect_daemon_inner(shared, url, network, stop).await;
                } else {
                    local_catch_up(shared, url, network, stop).await;
                }
            }
            Err(e) => {
                let short = short_error(&e);
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.local_starting = false;
                if connect_now {
                    sh.daemon_status = daemon::ConnStatus::Failed;
                    sh.daemon_error = short.clone();
                }
                sh.say(Severity::Err, format!("local node: {short}"));
            }
        }
    });
}

/// What keeps a `/local` detail poll alive.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LocalSource {
    /// This app's own child, which dies with the app.
    Child,
    /// A unit under systemd, which outlives it and has no handle here.
    Service,
}

impl LocalSource {
    /// Whether the node this poll describes is still the one running. Both
    /// cases answer the same RPC; only the thing that owns the process
    /// differs, and with it how the poll learns it is over.
    fn running(self, sh: &Shared, url: &str, network: &str) -> bool {
        match self {
            Self::Child => sh.local.as_ref().is_some_and(|node| node.rpc_url == url),
            Self::Service => {
                sh.local.is_none()
                    && sh.local_service.active
                    && sh.local_service_for.as_deref() == Some(network)
            }
        }
    }
}

/// Re-read the local node's own status on its own clock, for `/local`.
///
/// `daemon.height` is the tip of whichever node the wallet has dialled, and a
/// node that was started to catch up is deliberately not that node until it
/// has. This loop talks to the node directly, so it keeps reporting while the
/// wallet is locked, while the wallet is on a remote, and while nobody is
/// looking at the pane — the node does not stop for any of those. A failed
/// read clears the number instead of leaving a height no answering node stands
/// behind, and the loop ends only when that node is gone.
///
/// It is the same loop for a child and for a systemd unit: the only difference
/// is what says "still running", since a service has no handle to drop.
pub(super) async fn local_poll(
    shared: Arc<Mutex<Shared>>,
    url: String,
    network: String,
    stop: Arc<Stop>,
    source: LocalSource,
) {
    let mut prev: Option<(u64, Instant)> = None;
    loop {
        let running = {
            let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            !stop.requested() && source.running(&sh, &url, &network)
        };
        if !running {
            break;
        }
        let read = tokio::time::timeout(TIP_WAIT, local::info(&url)).await;
        let log = local::log_lines(&network, 8);
        // The guard is scoped to the update: it must not live across the
        // sleep below, which the spawn requires to be a Send future.
        {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            if source.running(&sh, &url, &network) {
                match read {
                    Ok(Ok(info)) => {
                        // Rate only from a measurement that moved, and only from
                        // a pair taken while the node was up: a restart would
                        // otherwise read as one enormous burst.
                        let now = Instant::now();
                        if let Some((h, at)) = prev {
                            let dt = now.duration_since(at).as_secs_f64();
                            let moved = info.height.saturating_sub(h);
                            if dt > 0.5 && info.height >= h && moved > 0 {
                                sh.local_rate = moved as f64 / dt;
                            } else if moved == 0 {
                                sh.local_rate = 0.0;
                            }
                        }
                        prev = Some((info.height, now));
                        sh.local_tip = Some(info.height);
                        sh.local_info = Some(info);
                        sh.local_error = None;
                    }
                    Ok(Err(e)) => {
                        // The port answers but not the RPC (a half-open server, a
                        // disabled RPC): keep the last height out of the pane and
                        // quote what came back.
                        sh.local_error = Some(short_error(&e));
                        sh.local_rate = 0.0;
                        prev = None;
                    }
                    Err(_) => {
                        sh.local_error = Some(format!("no answer in {}s", TIP_WAIT.as_secs()));
                        sh.local_rate = 0.0;
                        prev = None;
                    }
                }
                sh.local_log = log;
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(LOCAL_TIP_POLL) => {}
            _ = stop.wait() => break,
        }
    }
    // Leave no status behind for a node that is no longer running, unless
    // a newer one has already taken the field.
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    if source == LocalSource::Service {
        // The unit is gone: the next start may spawn a poll of its own.
        sh.local_service_detail = false;
    }
    if !sh.local.as_ref().is_some_and(|node| node.rpc_url != url) {
        sh.local_tip = None;
        sh.local_error = None;
        sh.local_info = None;
        sh.local_rate = 0.0;
        sh.local_log.clear();
    }
}

/// Keep the current daemon while the local node syncs, and switch when its
/// tip reaches the one the wallet is already using. A cancelled switch, a
/// stopped child or a manual `/connect` ends the loop instead of fighting it.
pub(super) async fn local_catch_up(
    shared: Arc<Mutex<Shared>>,
    url: String,
    network: String,
    stop: Arc<Stop>,
) {
    let mut failures = 0u32;
    loop {
        if stop.requested() {
            return;
        }
        let (running, remote_tip, connected) = {
            let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            (
                sh.local.as_ref().is_some_and(|node| node.rpc_url == url),
                sh.tip,
                sh.daemon_url == url && sh.daemon_status != daemon::ConnStatus::Failed,
            )
        };
        // The child was stopped or replaced, or the user already dialled it.
        if !running || connected {
            return;
        }
        let height =
            match tokio::time::timeout(TIP_WAIT, SimpleRequestTransport::new(url.clone())).await {
                Ok(Ok(daemon)) => {
                    use monero_wallet::interface::ProvidesBlockchainMeta;
                    match tokio::time::timeout(TIP_WAIT, daemon.latest_block_number()).await {
                        Ok(Ok(tip)) => Some(tip as u64),
                        _ => None,
                    }
                }
                _ => None,
            };
        match height {
            Some(local_tip) => {
                failures = 0;
                if local_tip >= remote_tip {
                    {
                        let mut sh = lock_shared(&shared);
                        sh.say(Severity::Ok, "local node caught up — switching to it");
                    }
                    connect_daemon_inner(shared, url, network, stop).await;
                    return;
                }
                let mut sh = lock_shared(&shared);
                sh.say(
                    Severity::Info,
                    format!("local node syncing {local_tip}/{remote_tip}…"),
                );
            }
            None => {
                failures += 1;
                if failures >= 3 {
                    let mut sh = lock_shared(&shared);
                    sh.say(
                        Severity::Err,
                        "local node stopped answering — it may have died",
                    );
                    return;
                }
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(15)) => {}
            _ = stop.wait() => return,
        }
    }
}

// --- miner ---------------------------------------------------------------
