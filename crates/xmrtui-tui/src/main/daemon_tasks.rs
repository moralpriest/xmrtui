use super::*;

/// One line for the title bar. Full detail stays in the footer and
/// `/debug`; up there only the shape of the failure fits.
pub(super) fn short_error(e: &str) -> String {
    let e = e.split("message:").next().unwrap_or(e);
    let e = e.trim().trim_end_matches(['.', ',']);
    // Checked before "refused": a proxy that is not listening also refuses
    // the local connection, and "connection refused" hides the real fix.
    if tor::proxy_missing(e) {
        return tor::NOT_RUNNING.to_string();
    }
    if e.contains("refused") {
        return "connection refused".to_string();
    }
    if stale_channel(e) {
        return "connection closed".to_string();
    }
    if e.contains("timed out") || e.contains("timeout") {
        return "timed out".to_string();
    }
    if e.contains("dns") || e.contains("resolve") || e.contains("Name or service") {
        return "dns failed".to_string();
    }
    theme::clip(e, 48)
}

/// A height that is not known until a daemon answers: a date or txid
/// typed at restore time, or the tip a freshly generated wallet starts
/// at. Resolved before the scan loop may start, so a pending start never
/// turns into a genesis scan; on failure the hint stays and `scan_loop`
/// keeps waiting instead of guessing.
pub(super) async fn resolve_restore_hint(
    shared: &Arc<Mutex<Shared>>,
    url: &str,
    tip: u64,
) -> Option<u64> {
    let pending = shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone()?;
    let (hint, at_tip) = {
        let w = pending.lock().await;
        (w.start_hint.clone(), w.start_at_tip)
    };
    if hint.is_empty() && !at_tip {
        return None;
    }
    let mut w = pending.lock().await;
    if at_tip {
        // A wallet generated a moment ago holds nothing in a block that
        // already exists, so the first block worth scanning is the one
        // after the tip. Without a tip there is nothing to apply.
        if tip == 0 {
            return None;
        }
        let h = tip + 1;
        w.apply_start_height(h);
        let _ = save(&w);
        drop(w);
        shared.lock().unwrap_or_else(|e| e.into_inner()).say(
            Severity::Ok,
            format!("new wallet — scanning from tip {}", theme::num(tip)),
        );
        return Some(h);
    }
    match wallet::resolve_restore_start(url, &hint, tip).await {
        Ok(h) => {
            w.apply_start_height(h);
            let _ = save(&w);
            drop(w);
            shared.lock().unwrap_or_else(|e| e.into_inner()).say(
                Severity::Ok,
                format!("restore height {} ({hint})", theme::num(h)),
            );
            Some(h)
        }
        Err(e) => {
            drop(w);
            shared.lock().unwrap_or_else(|e| e.into_inner()).say(
                Severity::Err,
                format!("restore height {hint}: {e} — scanning paused"),
            );
            None
        }
    }
}

/// Adopt a daemon that has answered and restart the loops that follow it.
///
/// `/connect` and failover both end here, so "connected" means the same
/// thing either way: the same tip, the same remembered node, the same
/// generation bump that retires the old scan and heartbeat.
#[allow(clippy::too_many_arguments)]
pub(super) async fn install_daemon(
    shared: &Arc<Mutex<Shared>>,
    daemon: Daemon,
    url: &str,
    network: &str,
    tip: u64,
    started: Instant,
    ok: String,
    stop: &Arc<Stop>,
) {
    let gen = {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.daemon_url = url.to_string();
        sh.daemon_net = network.to_string();
        sh.daemon = Some(daemon.clone());
        sh.set_tip(tip);
        sh.daemon_status = daemon::ConnStatus::Ready;
        sh.daemon_error.clear();
        sh.node_health.retain(|h| h.url != url);
        sh.node_health.push(tui::NodeHealth {
            url: url.to_string(),
            ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
            height: tip,
            error: String::new(),
        });
        sh.say(Severity::Ok, ok);
        sh.bump_gen()
    };
    // Only a node that answered is worth remembering: a typo in `/connect`
    // should not be dialled again on the next unlock. This is also the line
    // that remembers the local node, so the next unlock restores it instead
    // of the remote it replaced.
    save_node(network, url);
    resolve_restore_hint(shared, url, tip).await;
    let lanes = FetchLanes::connect(url, daemon, FETCH_LANES - 1).await;
    spawn_scan(shared, lanes, url, gen, stop);
    tokio::spawn(tip_heartbeat(shared.clone(), gen, stop.clone()));
}

/// Dial a daemon and keep the wallet pointed at it. Returns the URL to
/// hold in app state; callers pass a URL already through
/// [`node_auth::adopt`] so any login is stored and stripped once.
pub(super) fn connect_daemon(ctx: &Ctx, app: &App, url: String) -> String {
    let shared = ctx.shared.clone();
    let stop = Arc::clone(&ctx.stop);
    // Read now, not on success: a `/network` typed while the dial is in
    // flight must not file this node under the other network.
    let network = app.network_name().to_lowercase();
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        // Dialling a remote does not stop a local node. A node is a process
        // with its own chain to sync, not a property of the wallet's
        // connection: locking the wallet, reopening it, or pointing it at a
        // remote must not throw away hours of bootstrapping. Stopping it is
        // its own action (`x` on /local).
        sh.daemon_url = url.clone();
        sh.daemon_net = network.clone();
        sh.daemon_status = daemon::ConnStatus::Connecting;
        sh.daemon_error.clear();
        sh.say(Severity::Info, format!("connecting {url}…"));
    }
    let shown = url.clone();
    ctx.rt.spawn(async move {
        // The Node pane's probe column starts with this dial: the row for
        // the node just connected must not look untested.
        let started = Instant::now();
        // An onion host becomes a loopback bridge here; `only` mode
        // refuses a clearnet host before a socket is opened. A stored
        // login is proved here too, so a 401 says what to do about it.
        match xmrtui_core::session::Session::connect_with_timeout(&shown, Duration::from_secs(30))
            .await
        {
            Ok(daemon) => {
                use monero_wallet::interface::ProvidesBlockchainMeta;
                match tokio::time::timeout(TIP_WAIT, daemon.latest_block_number()).await {
                    Ok(Ok(tip)) => {
                        install_daemon(
                            &shared,
                            daemon,
                            &shown,
                            &network,
                            tip as u64,
                            started,
                            format!("connected, tip {tip}"),
                            &stop,
                        )
                        .await;
                    }
                    Ok(Err(e)) => {
                        let mut sh = lock_shared(&shared);
                        sh.daemon_status = daemon::ConnStatus::Failed;
                        sh.daemon_error = short_error(&e.to_string());
                        sh.say(Severity::Err, format!("tip {shown}: {e}"));
                    }
                    Err(_) => {
                        let mut sh = lock_shared(&shared);
                        sh.daemon_status = daemon::ConnStatus::Failed;
                        sh.daemon_error = "timed out".to_string();
                        sh.say(Severity::Err, format!("tip {shown}: timed out"));
                    }
                }
            }
            Err(e) => {
                let mut sh = lock_shared(&shared);
                sh.daemon_status = daemon::ConnStatus::Failed;
                sh.daemon_error = short_error(&e);
                sh.say(Severity::Err, e);
            }
        }
    });
    url
}
