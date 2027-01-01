use super::*;

pub(super) fn open_debug(app: &mut App, clear: bool) {
    if clear {
        app.clear_log();
    }
    app.set_pane(Pane::Debug);
}

pub(super) fn debug_line(app: &mut App) {
    match app.prompt.trim() {
        "" | "status" => {}
        "clear" => {
            app.clear_log();
            app.flash(Severity::Info, "");
        }
        _ => app.note(Severity::Err, "unknown — status, clear, or /command"),
    }
    app.prompt.clear();
}

/// The menu index as the word `/network` takes.
pub(super) fn net_name(idx: usize) -> &'static str {
    ["mainnet", "stagenet", "testnet"][idx.min(2)]
}

/// Which network and URL Enter connects to. The highlighted pick wins
/// unless the custom field is focused with text in it — otherwise a
/// non-empty default would shadow every list selection (and every pick
/// would dial localhost while looking like seth).
///
/// The list spans every network, so a pick carries its own network: a
/// stagenet host is not a mainnet node, and dialling it as one would only
/// earn a refusal.
pub(super) fn pick_node(app: &App) -> Option<(usize, String)> {
    if app.focus == Some(tui::Focus::NodeUrl) && !app.node_url.trim().is_empty() {
        return Some((app.network_idx, app.node_url.trim().to_string()));
    }
    let rows = app.node_rows();
    if let Some((net, r)) = rows.get(app.node_sel) {
        return Some((*net, r.url()));
    }
    // The local node is the row after every curated remote on this
    // network; a filter for another one leaves the row out entirely.
    app.local_row_shown()
        .then(|| (app.network_idx, "local".to_string()))
}

pub(super) fn node_enter(ctx: &Ctx, app: &mut App) -> bool {
    let picked = pick_node(app);
    let Some((net, url)) = picked else {
        app.note(Severity::Err, "no node selected");
        return false;
    };
    // `local` is a keyword, not a URL: it starts this binary's own node.
    if url == "local" {
        if !app.unlocked {
            app.note(
                Severity::Err,
                "open a wallet first — the node needs its network",
            );
            return false;
        }
        app.lock_pane = None;
        app.focus = None;
        launch_local(ctx, app.network_name().to_string(), true);
        return false;
    }
    // A row from another network is a switch as well as a connect. The
    // wallet keys are per network, so an open wallet stays where it is
    // and the pick says why instead of quietly dialling the wrong chain.
    if net != app.network_idx {
        if app.unlocked {
            app.note(
                Severity::Err,
                format!(
                    "on {} — lock the wallet to switch to {}",
                    app.network_name(),
                    net_name(net)
                ),
            );
            return false;
        }
        app.network_idx = net;
        app.note(Severity::Info, format!("network: {}", net_name(net)));
    }
    let url = node_auth::adopt(&nodes::resolve(net, &url));
    app.u_daemon = url.clone();
    app.node_url = url.clone();
    if !app.unlocked {
        app.lock_pane = None;
        app.focus = None;
    }
    connect_daemon(ctx, app, url);
    false
}

/// Enter in Add node: normalize the host, store an optional login, and
/// dial it. Validation leaves the card open with focus on the field to fix.
pub(super) fn submit_add_node(ctx: &Ctx, app: &mut App) {
    let result = {
        let Some(card) = app.add_node.as_ref() else {
            return;
        };
        let raw = card.url.trim();
        let user = card.user.trim();
        if raw.is_empty() {
            Err((tui::Focus::AddNodeUrl, "enter a node host or URL"))
        } else if user.is_empty() && !card.password.is_empty() {
            Err((
                tui::Focus::AddNodeUser,
                "enter a username for that password",
            ))
        } else {
            let url = nodes::resolve(app.network_idx, raw);
            Ok(node_auth::adopt_login(&url, user, card.password.as_str()))
        }
    };
    let url = match result {
        Ok(url) => url,
        Err((focus, msg)) => {
            app.focus = Some(focus);
            app.note(Severity::Err, msg);
            return;
        }
    };
    app.cancel_add_node();
    app.lock_pane = None;
    app.focus = None;
    app.u_daemon = url.clone();
    app.node_url = url.clone();
    connect_daemon(ctx, app, url);
}

/// `x` on `/local`: stop the child, and only the child.
///
/// The chain on disk is untouched, so the next start resumes from the last
/// block it had instead of bootstrapping again. A start that is still in
/// flight has no handle to terminate yet, so it is told to stop as soon as it
/// has one rather than being forgotten.
/// Run `/bootstrap send`, `/bootstrap stop`, or `/bootstrap receive <ticket>`
/// inside the TUI, automatically pausing and restarting the local mainnet node.
pub(super) fn run_bootstrap(
    ctx: &Ctx,
    app: &mut App,
    action: Option<String>,
    ticket: Option<String>,
) {
    if let Err(e) = xmrtui_core::bootstrap::ensure_mainnet(app.network_name()) {
        toast_err(ctx, e);
        return;
    }

    match action.as_deref() {
        Some("stop") => {
            let tx = {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                let tx = sh.bootstrap_stop.take();
                if tx.is_some() {
                    sh.bootstrap_status = "stopping…".to_string();
                    sh.bootstrap_ticket = None;
                }
                tx
            };
            if let Some(tx) = tx {
                let _ = tx.send(());
                toast(ctx, "Stopping bootstrap sender…");
            } else {
                toast(ctx, "No bootstrap transfer is currently running.");
            }
        }
        Some("send") => {
            app.set_pane(Pane::Local);
            let (already, child) = {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh.bootstrap_stop.is_some() {
                    (true, None)
                } else {
                    (false, sh.local.take())
                }
            };
            if already {
                toast(
                    ctx,
                    "Bootstrap already serving — run /bootstrap stop (or press b in /local) to stop.",
                );
                return;
            }

            let had_child = child.is_some();
            let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
            {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.bootstrap_stop = Some(stop_tx);
                sh.bootstrap_ticket = None;
                sh.bootstrap_status = "pausing local node & indexing mainnet chain…".to_string();
                if let Some(warn) = xmrtui_core::bootstrap::tor_warning(tor::mode()) {
                    sh.say(Severity::Info, format!("{warn} Indexing mainnet chain…"));
                } else {
                    sh.say(
                        Severity::Info,
                        "Pausing local node & indexing mainnet chain…",
                    );
                }
            }

            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let rpc = local::local_rpc_url(xmrtui_core::bootstrap::NETWORK);
                let (height, version) = match local::info(&rpc).await {
                    Ok(info) => (info.height, info.version),
                    Err(_) => (0, "unknown".to_string()),
                };

                if let Some(node) = child {
                    node.shutdown().await;
                }
                let guard = match xmrtui_core::bootstrap::ServiceGuard::pause_if_active() {
                    Ok(g) => g,
                    Err(e) => {
                        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                        sh.bootstrap_stop = None;
                        sh.bootstrap_status = format!("failed: {e}");
                        sh.say(Severity::Err, format!("bootstrap send: {e}"));
                        return;
                    }
                };
                if local::rpc_answers(&rpc) {
                    let _ = guard.resume();
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    sh.bootstrap_stop = None;
                    sh.bootstrap_status = format!("blocked: node still answering on {rpc}");
                    sh.say(
                        Severity::Err,
                        format!("bootstrap send: a mainnet node is still answering on {rpc} — stop it first"),
                    );
                    return;
                }

                let data_root = xmrtui_core::bootstrap::mainnet_data_dir();
                let prog_shared = shared.clone();
                let session = match xmrtui_core::bootstrap::start_send(
                    data_root,
                    height,
                    version,
                    move |ev| {
                        if let xmrtui_core::bootstrap::SendProgress::Indexing {
                            files_done,
                            files_total,
                            ..
                        } = ev
                        {
                            let msg = format!("indexing {files_done}/{files_total} files…");
                            let mut sh = prog_shared.lock().unwrap_or_else(|e| e.into_inner());
                            sh.bootstrap_status = msg.clone();
                            sh.say(Severity::Info, format!("Bootstrap {msg}"));
                        }
                    },
                )
                .await
                {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = guard.resume();
                        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                        sh.bootstrap_stop = None;
                        sh.bootstrap_status = format!("failed: {e}");
                        sh.say(Severity::Err, format!("bootstrap send failed: {e}"));
                        return;
                    }
                };

                copy_osc52(&session.ticket);
                {
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    sh.bootstrap_status =
                        "serving over QUIC/UDP (ticket copied — press b to stop)".to_string();
                    sh.bootstrap_ticket = Some(session.ticket.clone());
                    sh.say(
                        Severity::Ok,
                        "Bootstrap serving (ticket copied to clipboard) — press b in /local to stop",
                    );
                }

                let _ = stop_rx.await;
                session.shutdown().await;
                let _ = guard.resume();
                {
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    sh.bootstrap_stop = None;
                    sh.bootstrap_ticket = None;
                    sh.bootstrap_status.clear();
                    sh.say(
                        Severity::Info,
                        if had_child {
                            "Bootstrap stopped. Press Enter in /local to restart the local node."
                        } else {
                            "Bootstrap stopped."
                        },
                    );
                }
            });
        }
        Some("receive" | "recv") => {
            let Some(ticket) = ticket else {
                toast_err(ctx, "usage: /bootstrap receive <ticket>");
                return;
            };
            app.set_pane(Pane::Local);
            let child = {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.bootstrap_ticket = None;
                sh.bootstrap_status = "connecting over QUIC/UDP…".to_string();
                sh.local.take()
            };
            if let Some(warn) = xmrtui_core::bootstrap::tor_warning(tor::mode()) {
                toast(ctx, format!("{warn} Connecting…"));
            } else {
                toast(ctx, "Connecting to bootstrap sender over QUIC/UDP…");
            }
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                if let Some(node) = child {
                    node.shutdown().await;
                }
                let guard = match xmrtui_core::bootstrap::ServiceGuard::pause_if_active() {
                    Ok(g) => g,
                    Err(e) => {
                        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                        sh.say(Severity::Err, format!("bootstrap receive: {e}"));
                        return;
                    }
                };
                let data_root = xmrtui_core::bootstrap::mainnet_data_dir();
                let prog_shared = shared.clone();
                let res = xmrtui_core::bootstrap::receive_chain(
                    &ticket,
                    data_root,
                    false,
                    |_| Ok(()),
                    move |ev| {
                        let msg = match ev {
                            xmrtui_core::bootstrap::ReceiveProgress::Connecting => {
                                "Bootstrap: connecting over QUIC/UDP…".to_string()
                            }
                            xmrtui_core::bootstrap::ReceiveProgress::ManifestVerified(m) => {
                                format!(
                                    "Bootstrap: verified mainnet height {} ({} files), downloading…",
                                    m.height, m.file_count
                                )
                            }
                            xmrtui_core::bootstrap::ReceiveProgress::Downloading {
                                bytes_done,
                                bytes_total,
                            } => {
                                if bytes_done == 0 {
                                    format!(
                                        "Bootstrap: downloading {:.2} GiB (resumable)…",
                                        bytes_total as f64 / (1024.0 * 1024.0 * 1024.0)
                                    )
                                } else {
                                    "Bootstrap: download verified, exporting…".to_string()
                                }
                            }
                            xmrtui_core::bootstrap::ReceiveProgress::Exporting {
                                files_done,
                                files_total,
                            } => {
                                format!("Bootstrap: exporting {files_done}/{files_total} files…")
                            }
                            xmrtui_core::bootstrap::ReceiveProgress::Swapping => {
                                "Bootstrap: swapping verified chain into place…".to_string()
                            }
                            xmrtui_core::bootstrap::ReceiveProgress::Done(m) => {
                                format!("Bootstrap complete! Installed mainnet height {}.", m.height)
                            }
                        };
                        let mut sh = prog_shared.lock().unwrap_or_else(|e| e.into_inner());
                        sh.bootstrap_status = msg.clone();
                        sh.say(Severity::Info, msg);
                    },
                )
                .await;
                let _ = guard.resume();
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                match res {
                    Ok(m) => {
                        sh.bootstrap_status =
                            format!("complete (mainnet height {})", m.height);
                        sh.say(
                            Severity::Ok,
                            format!("Mainnet bootstrap complete (height {}).", m.height),
                        );
                    }
                    Err(e) => {
                        sh.bootstrap_status = format!("failed: {e}");
                        sh.say(Severity::Err, format!("bootstrap receive failed: {e}"));
                    }
                }
            });
        }
        _ => toast(
            ctx,
            "usage: /bootstrap send  |  /bootstrap stop  |  /bootstrap receive <ticket>",
        ),
    }
}

pub(super) fn local_stop(ctx: &Ctx) {
    let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
    // Stopped means stopped: the auto-start at the next unlock must not
    // resurrect what the user just turned off. A restart or `/set local
    // on` is the way back.
    sh.local_declined = true;
    if sh.local_starting {
        sh.local_cancel = true;
        sh.say(
            Severity::Info,
            "local node stops when it finishes starting…",
        );
        return;
    }
    if sh.local.is_none() {
        // A unit is not this app's to kill: `s` reports it, and stopping it
        // is systemd's job, because it would come back at the next login.
        if sh.local_service.active {
            let network = sh.local_service_for.clone().unwrap_or_default();
            sh.say(
                Severity::Info,
                format!(
                    "the node runs under systemd — systemctl --user stop {}",
                    local::service_name(&network)
                ),
            );
            return;
        }
        sh.say(Severity::Info, "no local node is running");
        return;
    }
    let was_dialled = sh
        .local
        .as_ref()
        .is_some_and(|node| node.rpc_url == sh.daemon_url);
    // Dropping the handle SIGTERMs the child; `Drop` reaps it off-thread, so
    // the event loop does not wait for the database to flush.
    sh.local = None;
    sh.local_tip = None;
    sh.local_info = None;
    sh.local_rate = 0.0;
    sh.local_log.clear();
    sh.local_error = None;
    if was_dialled {
        // The wallet was pointed at that node: it is not reachable now, and
        // pretending the connection is still up would hide the real cause
        // behind "connection refused" on the next tip check.
        sh.daemon_status = daemon::ConnStatus::Failed;
        sh.daemon_error = "local node stopped".to_string();
        sh.say(
            Severity::Info,
            "local node stopped — its chain is kept; pick a node in /connect",
        );
    } else {
        sh.say(Severity::Info, "local node stopped — its chain is kept");
    }
}

/// Enter on `/local`: start the child, or dial it once it is already up.
/// The one thing it must not do is start a second process, so a running
/// child is a connect — which is what `launch_local` already does.
pub(super) fn local_enter(ctx: &Ctx, app: &mut App) {
    app.focus = None;
    let url = local::rpc_url(app.network_name());
    let connected = app.local_running
        && app.daemon.url == url
        && app.daemon.status != daemon::ConnStatus::Failed;
    if connected {
        toast(ctx, "already on the local node");
        return;
    }
    // Something already answering is either a service node or a manual
    // one; spawning a child would only fight it for the RPC port. A TCP
    // probe, not `systemctl`: this runs on the event loop.
    if !app.local_running && local::rpc_answers(&url) {
        toast(ctx, "local node is already running — dialling it");
        let url = node_auth::adopt(&url);
        connect_daemon(ctx, app, url);
        return;
    }
    launch_local(ctx, app.network_name().to_string(), true);
}

/// `/service`: the same local child, under the user's systemd instead of this
/// process. Nothing is installed on a bare invocation — writing a unit, and
/// enabling and starting it, is an explicit act.
pub(super) fn run_service(ctx: &Ctx, network: String, action: Option<String>) {
    let action = action.map(|a| a.to_ascii_lowercase());
    match action.as_deref() {
        None | Some("status") => {
            // `systemctl` can block on a wedged user manager; asking it from
            // here would freeze the TUI, since this is the event loop.
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let asked = network.clone();
                let state = tokio::task::spawn_blocking(move || local::service_state(&asked))
                    .await
                    .unwrap_or_default();
                let unit = local::service_unit_path(&network);
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if !state.installed {
                    sh.say(
                        Severity::Info,
                        format!("no cuprate service for {network} — /service install"),
                    );
                    return;
                }
                let what = match (state.enabled, state.active) {
                    (_, true) => "running",
                    (true, false) => "enabled, stopped",
                    (false, false) => "installed, disabled",
                };
                sh.say(
                    Severity::Info,
                    format!("cuprate service {what} — {}", unit.display()),
                );
            });
        }
        Some("install") => {
            // The lock is released before the toast: `toast_err` takes the
            // same `std::sync::Mutex`, which is not reentrant, so reporting
            // it from inside this block would hang the event loop for good.
            let ours = {
                let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.local.is_some() || sh.local_starting
            };
            if ours {
                toast_err(
                    ctx,
                    "stop this app's local node first (x on /local) — the service needs its port",
                );
                return;
            }
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let result = tokio::task::spawn_blocking({
                    let network = network.clone();
                    move || local::install_service(&network)
                })
                .await;
                report_service(shared, result, |path| {
                    format!("cuprate service installed and started — {}", path.display())
                });
            });
        }
        Some("remove" | "uninstall") => {
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let result = tokio::task::spawn_blocking({
                    let network = network.clone();
                    move || local::remove_service(&network)
                })
                .await;
                report_service(shared, result, |_| {
                    format!("cuprate service removed for {network} — the chain is kept")
                });
            });
        }
        Some(other) => toast_err(
            ctx,
            format!("usage: /service [install|remove|status] — not {other}"),
        ),
    }
}

pub(super) fn report_service(
    shared: Arc<Mutex<Shared>>,
    result: Result<Result<std::path::PathBuf, String>, tokio::task::JoinError>,
    ok: impl FnOnce(&std::path::PathBuf) -> String,
) {
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    match result {
        Ok(Ok(path)) => sh.say(Severity::Ok, ok(&path)),
        Ok(Err(e)) => sh.say(Severity::Err, format!("service: {e}")),
        Err(e) => sh.say(Severity::Err, format!("service: {e}")),
    }
}

/// `/watch [status|install <password-file> [mins]|remove]`: manage the
/// watch-only background sync & desktop notification timer.
pub(super) fn run_watch(
    ctx: &Ctx,
    app: &App,
    action: Option<String>,
    arg1: Option<String>,
    arg2: Option<String>,
) {
    let network = app.network_name().to_string();
    let action = action.map(|a| a.to_ascii_lowercase());
    match action.as_deref() {
        None | Some("status") => {
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let asked = network.clone();
                let state = tokio::task::spawn_blocking(move || watch::timer_status(&asked))
                    .await
                    .unwrap_or(watch::TimerState::NotInstalled);
                let unit = watch::timer_unit_path(&network);
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if state == watch::TimerState::NotInstalled {
                    sh.say(
                        Severity::Info,
                        format!(
                            "no watch-only timer for {network} — /watch enable [mins]"
                        ),
                    );
                } else {
                    sh.say(
                        Severity::Info,
                        format!(
                            "watch-only timer {} — {}",
                            state.label(),
                            unit.display()
                        ),
                    );
                }
            });
        }
        Some("enable" | "on") => {
            let interval = match arg1.as_deref() {
                None => watch::DEFAULT_INTERVAL_MINS,
                Some(s) => match s.parse::<u32>() {
                    Ok(m) if m >= 1 => m,
                    _ => {
                        toast_err(ctx, "interval must be a positive number of minutes");
                        return;
                    }
                },
            };
            let (wallet_arc, daemon_url) = {
                let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                let url = if sh.daemon_url.is_empty() {
                    local::rpc_url(&network)
                } else {
                    sh.daemon_url.clone()
                };
                (sh.wallet.clone(), url)
            };
            let Some(wallet_arc) = wallet_arc else {
                toast_err(ctx, "unlock a wallet first");
                return;
            };
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let provisioned = {
                    let w = wallet_arc.lock().await;
                    watch::provision_watch_wallet(&w, &network)
                };
                let (wallet_path, pass_file) = match provisioned {
                    Ok(pair) => pair,
                    Err(e) => {
                        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                        sh.say(Severity::Err, format!("watch: {e}"));
                        return;
                    }
                };
                let net_for_job = network.clone();
                let result = tokio::task::spawn_blocking(move || {
                    watch::install_timer(
                        &net_for_job,
                        &wallet_path,
                        &pass_file,
                        &daemon_url,
                        interval,
                        false,
                    )
                })
                .await;
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                match result {
                    Ok(Ok((_, tmr))) => sh.say(
                        Severity::Ok,
                        format!(
                            "watch-only alerts enabled ({interval}m, view key only) — {}",
                            tmr.display()
                        ),
                    ),
                    Ok(Err(e)) => sh.say(Severity::Err, format!("watch: {e}")),
                    Err(e) => sh.say(Severity::Err, format!("watch: {e}")),
                }
            });
        }
        Some("install") => {
            let Some(pass_arg) = arg1 else {
                toast_err(ctx, "usage: /watch install <password-file> [mins]");
                return;
            };
            let interval = match arg2.as_deref() {
                None => watch::DEFAULT_INTERVAL_MINS,
                Some(s) => match s.parse::<u32>() {
                    Ok(m) if m >= 1 => m,
                    _ => {
                        toast_err(ctx, "interval must be a positive number of minutes");
                        return;
                    }
                },
            };
            let (wallet_arc, daemon_url) = {
                let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                let url = if sh.daemon_url.is_empty() {
                    local::rpc_url(&network)
                } else {
                    sh.daemon_url.clone()
                };
                (sh.wallet.clone(), url)
            };
            let Some(wallet_arc) = wallet_arc else {
                toast_err(ctx, "unlock a watch-only wallet first");
                return;
            };
            let pass_file = PathBuf::from(pass_arg);
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let wallet_path = {
                    let w = wallet_arc.lock().await;
                    if let Err(e) = watch::require_watch_only(&w) {
                        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                        sh.say(Severity::Err, e);
                        return;
                    }
                    w.file.clone()
                };
                let net_for_job = network.clone();
                let result = tokio::task::spawn_blocking(move || {
                    watch::install_timer(
                        &net_for_job,
                        &wallet_path,
                        &pass_file,
                        &daemon_url,
                        interval,
                        false,
                    )
                })
                .await;
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                match result {
                    Ok(Ok((_, tmr))) => sh.say(
                        Severity::Ok,
                        format!(
                            "watch-only timer installed ({interval}m) — {}",
                            tmr.display()
                        ),
                    ),
                    Ok(Err(e)) => sh.say(Severity::Err, format!("watch: {e}")),
                    Err(e) => sh.say(Severity::Err, format!("watch: {e}")),
                }
            });
        }
        Some("remove" | "uninstall" | "disable" | "off") => {
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let net_for_job = network.clone();
                let result =
                    tokio::task::spawn_blocking(move || watch::remove_timer(&net_for_job)).await;
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                match result {
                    Ok(Ok(())) => sh.say(
                        Severity::Ok,
                        format!("watch-only timer removed for {network}"),
                    ),
                    Ok(Err(e)) => sh.say(Severity::Err, format!("watch: {e}")),
                    Err(e) => sh.say(Severity::Err, format!("watch: {e}")),
                }
            });
        }
        Some(other) => toast_err(
            ctx,
            format!("usage: /watch [status|enable [mins]|disable|install <password-file> [mins]|remove] — not {other}"),
        ),
    }
}

/// `r` in the Node pane: ask every listed node for its height and keep the
/// time it took. One node's silence must not hold the rest, so the probes
/// run together and the round is published once, whole.
pub(super) fn nodes_test(ctx: &Ctx, app: &App) {
    // A second round would race the first one's answers into the same
    // rows; the running round is already the answer to another press.
    let busy = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .node_testing;
    if busy {
        toast_err(ctx, "a node test is already running");
        return;
    }
    // Every row on screen is tested: a filter that hides a network means
    // those probes would be paid for and never seen.
    let urls: Vec<String> = app.node_rows().iter().map(|(_, r)| r.url()).collect();
    let total = urls.len();
    let asked: Vec<String> = urls.clone();
    let shared = ctx.shared.clone();
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.node_testing = true;
        sh.node_health.clear();
        sh.say(Severity::Info, format!("testing {total} nodes…"));
    }
    ctx.rt.spawn(async move {
        let mut handles = Vec::with_capacity(urls.len());
        for (i, url) in urls.into_iter().enumerate() {
            handles.push((i, tokio::spawn(probe_node(url))));
        }
        let mut results: Vec<Option<tui::NodeHealth>> = vec![None; total];
        for (i, handle) in handles {
            if let Ok(answer) = handle.await {
                results[i] = Some(answer);
            }
        }
        let results: Vec<tui::NodeHealth> = results.into_iter().flatten().collect();
        let up = results.iter().filter(|h| h.error.is_empty()).count();
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.node_testing = false;
        // Only the rows just measured are replaced: changing the filter
        // must not throw away the answers for the networks it hid.
        sh.node_health.retain(|h| !asked.contains(&h.url));
        sh.node_health.extend(results);
        sh.say(
            if up == 0 { Severity::Err } else { Severity::Ok },
            format!("{up} of {total} nodes answered — enter connects"),
        );
    });
}

/// Time one node's height, through the same Tor routing a connect uses.
/// The clock stops at the answer, not at the socket: a node that accepts
/// a connection and then says nothing is not fast.
pub(super) async fn probe_node(url: String) -> tui::NodeHealth {
    let started = Instant::now();
    let wait = if tor::is_onion(&url) {
        ONION_PROBE_WAIT
    } else {
        NODE_PROBE_WAIT
    };
    let ask = async {
        let daemon = xmrtui_core::session::Session::connect_with_timeout(&url, wait)
            .await
            .map_err(|e| e.to_string())?;
        use monero_wallet::interface::ProvidesBlockchainMeta;
        daemon
            .latest_block_number()
            .await
            .map_err(|e| e.to_string())
    };
    match tokio::time::timeout(wait, ask).await {
        Ok(Ok(height)) => tui::NodeHealth {
            url,
            ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
            height: height as u64,
            error: String::new(),
        },
        Ok(Err(e)) => tui::NodeHealth {
            url,
            ms: 0,
            height: 0,
            error: short_error(&e),
        },
        Err(_) => tui::NodeHealth {
            url,
            ms: 0,
            height: 0,
            error: "timed out".to_string(),
        },
    }
}
