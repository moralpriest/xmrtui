use super::*;

/// Commands available before a wallet exists. Connecting is just HTTP,
/// so `/node` and `/connect` work locked; everything else is refused with
/// a reason rather than a bare "no".
pub(super) fn run_command_locked(ctx: &Ctx, app: &mut App, c: cmd::Parsed) -> bool {
    app.prompt.clear();
    app.menu_sel = 0;
    match c {
        cmd::Parsed::WalletDelete { name } => wallet_delete(app, name),
        cmd::Parsed::WalletRename { from, to } => wallet_rename(app, from, to),
        cmd::Parsed::UnlockMode(m, name_arg) => match m {
            cmd::UnlockModeCmd::Open => open_wallet_picker(app, name_arg),
            cmd::UnlockModeCmd::Create => open_unlock_form(app, tui::UnlockMode::Create),
            cmd::UnlockModeCmd::Restore => open_unlock_form(app, tui::UnlockMode::Restore),
        },
        cmd::Parsed::Update { action } => run_update_cmd(ctx, action.as_deref()),
        cmd::Parsed::Debug { clear } => open_debug(app, clear),
        cmd::Parsed::Check {
            txid,
            tx_key,
            address,
        } => check_tx_proof(ctx, app, txid, tx_key, address),
        cmd::Parsed::CheckUsage => toast_err(
            ctx,
            "usage: /check <txid> <tx key> <address> — p in a send copies all three",
        ),
        // A tip is a public address, so it needs no keys: the card opens
        // on the lock screen too, where a new user is most likely to look
        // for it.
        cmd::Parsed::Donate { amount } => app.open_donate_card(amount.as_deref()),
        cmd::Parsed::Network { arg } => network_cmd(ctx, app, arg),
        // A palette is a preference, not wallet state: it works on the
        // lock screen too, which is where a new user first sees the app.
        cmd::Parsed::Lang { name } => match name.as_deref() {
            Some(n) => match i18n::Lang::parse(n) {
                Some(lang) => {
                    i18n::set(lang);
                    i18n::save_current();
                    toast(ctx, format!("language: {} ({})", lang.name(), lang.code()));
                }
                None => toast_err(
                    ctx,
                    "unknown language — try: en, es, fr, de, pt, ru, zh, ja",
                ),
            },
            None => {
                app.open_lang_picker();
            }
        },
        cmd::Parsed::Theme { name } => theme_cmd(ctx, app, name),
        // A cue nobody can hear on demand is a cue nobody knows about.
        cmd::Parsed::Sound { cue } => sound_cmd(ctx, app, cue.as_deref()),
        // Nor is a currency a wallet thing: the welcome screen quotes a
        // price too, so this belongs here beside the theme.
        cmd::Parsed::Fiat { arg } => fiat_cmd(ctx, app, arg.as_deref()),
        // A display toggle, so it works before a wallet is open as well.
        cmd::Parsed::Stealth { arg } => stealth_cmd(ctx, app, arg.as_deref()),
        cmd::Parsed::Connect { arg } => match arg.as_deref() {
            // The network comes from the wallet, so there is nothing to
            // start before one is open.
            Some("local") => app.note(Severity::Err, "open a wallet first — then 5 Node → local"),
            Some(a) => {
                let url = node_auth::adopt(&nodes::resolve(app.network_idx, a));
                app.u_daemon = url.clone();
                app.node_url = url.clone();
                connect_daemon(ctx, app, url);
            }
            None => open_node_list(app),
        },
        cmd::Parsed::Fee { arg } => set_fee_level(ctx, app, arg.as_deref()),
        // Settings are preferences, not wallet state: the welcome screen is
        // exactly where someone decides what the app should quote.
        cmd::Parsed::Set { key, value } => apply_set(ctx, app, &key, &value),
        // A route is not wallet state: choosing Tor before opening a file
        // is the normal order when the node is a `.onion`.
        cmd::Parsed::Tor { arg } => set_tor(ctx, app, arg.as_deref()),
        cmd::Parsed::Close => app.note(Severity::Info, "no wallet is open — nothing to close"),
        cmd::Parsed::Quit => return true,
        _ => app.note(Severity::Err, "that needs an open wallet"),
    }
    false
}

/// `/set <key> <value>`. Split out of the two command handlers because
/// none of these need keys — `/set fiat usd` on the welcome screen has to
/// work, or the price can only be turned on after the wallet is open.
pub(super) fn apply_set(ctx: &Ctx, app: &mut App, key: &str, value: &str) {
    match key {
        // The key is a credential in the environment, not a setting: a
        // value typed here would sit in the clear in a settings file, and
        // a swap routed by a typo is worse than a restart.
        "key" => {
            let why = if swap::CypherGoat::from_env().ready() {
                "the cyphergoat key comes from CYPHERGOAT_API_KEY, not from here"
            } else {
                "no swap access — set CYPHERGOAT_API_KEY (or .env), or XMRTUI_RELAY, then restart"
            };
            toast_err(ctx, why);
        }
        "theme" => theme_cmd(ctx, app, Some(value.to_string())),
        "fiat" => fiat_cmd(ctx, app, Some(value)),
        "sound" => match value.trim() {
            "on" => {
                app.sound = true;
                toast(ctx, "receive bell on");
            }
            "off" => {
                app.sound = false;
                toast(ctx, "receive bell off — the flash stays");
            }
            _ => toast_err(ctx, "usage: /set sound on|off"),
        },
        "lock" => match value.trim().parse::<u64>() {
            Ok(0) => {
                app.lock_after = Duration::ZERO;
                toast(ctx, "auto-lock off — keys stay open until ⌃L");
            }
            Ok(secs) => {
                app.lock_after = Duration::from_secs(secs);
                // The clock starts now, not at the last key: the command
                // itself is input.
                app.last_input = Instant::now();
                toast(ctx, format!("auto-lock after {secs}s idle"));
            }
            Err(_) => toast_err(ctx, "usage: /set lock <seconds, 0 = off>"),
        },
        "tor" => set_tor(ctx, app, Some(value)),
        "local" => set_local(ctx, app, Some(value)),
        "failover" => match value.trim() {
            "on" => {
                ctx.shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .failover = true;
                toast(ctx, "node failover on");
            }
            "off" => {
                ctx.shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .failover = false;
                toast(
                    ctx,
                    "node failover off — a dead node is reported, not replaced",
                );
            }
            _ => toast_err(ctx, "usage: /set failover on|off"),
        },
        "swap" => set_swap(ctx, app, value),
        "swap-save" => match value.trim() {
            "on" => {
                swap::set_swap_save(true);
                toast(ctx, "swap order saving on");
            }
            "off" => {
                swap::set_swap_save(false);
                app.swap.history.clear();
                let wallet_arc = ctx.shared.lock().ok().and_then(|mut sh| {
                    sh.swap_history.clear();
                    sh.wallet.clone()
                });
                ctx.rt.spawn(async move {
                    if let Some(w_arc) = wallet_arc {
                        let mut w = w_arc.lock().await;
                        if !w.swap_history.is_empty() {
                            w.swap_history.clear();
                            let _ = wallet::save(&w);
                        }
                    }
                });
                toast(ctx, "swap order saving off — saved orders cleared");
            }
            _ => toast_err(ctx, "usage: /set swap-save on|off"),
        },
        "auto-update" => set_auto_update(ctx, value),
        _ => toast_err(
            ctx,
            "usage: /set theme|fiat|lock|sound|tor|local|swap|swap-save|failover|auto-update <value>",
        ),
    }
}

pub(super) fn set_auto_update(ctx: &Ctx, value: &str) {
    match value.trim() {
        "on" => match update::set_auto_update(true) {
            Ok(()) => toast(ctx, "auto-update on — checks for new releases on launch"),
            Err(e) => toast_err(ctx, format!("auto-update: {e}")),
        },
        "off" => match update::set_auto_update(false) {
            Ok(()) => toast(ctx, "auto-update off — run /update to check manually"),
            Err(e) => toast_err(ctx, format!("auto-update: {e}")),
        },
        _ => toast_err(ctx, "usage: /set auto-update on|off"),
    }
}

pub(super) fn run_update_cmd(ctx: &Ctx, action: Option<&str>) {
    match action {
        Some("on") => set_auto_update(ctx, "on"),
        Some("off") => set_auto_update(ctx, "off"),
        None => {
            toast(ctx, "checking for updates…");
            spawn_auto_update(ctx, true);
        }
        Some(_) => toast_err(ctx, "usage: /update [on|off]"),
    }
}

pub(super) fn spawn_auto_update(ctx: &Ctx, manual: bool) {
    let shared = ctx.shared.clone();
    let current = env!("CARGO_PKG_VERSION").to_string();
    ctx.rt.spawn(async move {
        let res = update::check_and_update(&current).await;
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        match res {
            Ok(update::UpdateOutcome::Updated { to, .. }) => {
                sh.say(
                    Severity::Ok,
                    format!("updated to {to} — restart xmrtui to use the new version"),
                );
            }
            Ok(update::UpdateOutcome::Available { latest, reason }) => {
                sh.say(
                    Severity::Info,
                    format!("xmrtui {latest} available ({reason})"),
                );
            }
            Ok(update::UpdateOutcome::UpToDate { current, .. }) => {
                if manual {
                    sh.say(Severity::Ok, format!("xmrtui v{current} is up to date"));
                }
            }
            Err(e) => {
                if manual {
                    sh.say(Severity::Err, format!("update failed: {e}"));
                }
            }
        }
    });
}

/// `/set swap cyphergoat|ghostswap`: which service new quotes are asked
/// of this session. The choice is never written down — which counterparty
/// someone traded with is not a setting this app keeps.
pub(super) fn set_swap(ctx: &Ctx, app: &mut App, value: &str) {
    match swap::parse_rail(Some(value)) {
        Ok(rail) => switch_rail(ctx, app, rail),
        Err(e) => toast_err(ctx, e),
    }
}

/// Point new quotes at another rail. A switch throws the quote on screen
/// away — it was priced by the other service — but a live trade is left
/// alone: it belongs to the rail that made it, and refreshing it asks
/// there regardless of this choice.
pub(super) fn switch_rail(ctx: &Ctx, app: &mut App, rail: swap::Rail) {
    if app.swap.rail == rail {
        toast(ctx, format!("swaps already via {}", rail.label()));
        return;
    }
    if rail == swap::Rail::GhostSwap {
        if !swap::GHOSTSWAP_ENABLED {
            toast_err(ctx, swap::GHOST_DISABLED);
            return;
        }
        if !swap::GhostSwap::from_env().ready() {
            toast_err(ctx, swap::NO_KEY_GHOST);
            return;
        }
    }
    if let Ok(mut sh) = ctx.shared.lock() {
        sh.swap_rate = None;
        sh.swap_msg.clear();
    }
    app.swap.rail = rail;
    app.swap.rate = None;
    app.swap.message.clear();
    app.quote_sel = 0;
    toast(ctx, format!("swaps via {} — enter to quote", rail.label()));
}

/// `g` on the swap pane: toggle between CypherGoat and GhostSwap.
pub(super) fn toggle_swap_rail(ctx: &Ctx, app: &mut App) {
    if !swap::GHOSTSWAP_ENABLED {
        toast_err(ctx, swap::GHOST_DISABLED);
        return;
    }
    let next = match app.swap.rail {
        swap::Rail::CypherGoat => swap::Rail::GhostSwap,
        swap::Rail::GhostSwap => swap::Rail::CypherGoat,
    };
    switch_rail(ctx, app, next);
}

/// `f` on the swap pane: toggle between Floating and Fixed rate.
pub(super) fn toggle_swap_rate_mode(ctx: &Ctx, app: &mut App) {
    let next = app.swap.rate_mode.toggle();
    if next.is_fixed() && app.swap.rail == swap::Rail::GhostSwap {
        toast_err(
            ctx,
            "fixed rate is only available on CypherGoat — press g to switch rail",
        );
        return;
    }
    if let Ok(mut sh) = ctx.shared.lock() {
        sh.swap_rate = None;
        sh.swap_msg.clear();
    }
    app.swap.rate_mode = next;
    app.swap.rate = None;
    app.swap.message.clear();
    app.quote_sel = 0;
    toast(ctx, format!("swap rate: {} — enter to quote", next.label()));
}

/// `/set local [on|off]`: whether the local node is preferred at unlock.
///
/// A bare command reports. Turning it on starts the node now when a wallet
/// is open — the setting would otherwise wait for the next unlock, and
/// someone who just asked for local should not be told to come back later.
/// Turning it off leaves a running child alone: `x` on `/local` stops it,
/// and the chain on disk is kept either way.
pub(super) fn set_local(ctx: &Ctx, app: &mut App, value: Option<&str>) {
    match value.map(str::trim) {
        Some("on") => {
            app.local_auto = Some(true);
            save_local_auto(true);
            // Asking for it again undoes an `x` from this session; the
            // stop only refuses the start nobody asked for.
            ctx.shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .local_declined = false;
            if app.unlocked {
                let dial_now = app.daemon.url.is_empty();
                launch_local(ctx, app.network_name().to_string(), dial_now);
            } else {
                toast(ctx, "local node preferred — starts at the next unlock");
            }
        }
        Some("off") => {
            app.local_auto = Some(false);
            save_local_auto(false);
            toast(
                ctx,
                "local node not started at unlock — x on /local stops a running one",
            );
        }
        Some("") | None => {
            let state = match app.local_auto {
                Some(true) => "preferred at unlock",
                Some(false) => "started only on request",
                None => "starts at unlock once its chain exists",
            };
            toast(ctx, format!("local node: {state}"));
        }
        _ => toast_err(ctx, "usage: /set local on|off"),
    }
}

/// `/tor [on|off|only]`, also spelled `/set tor <value>`.
///
/// The setting applies to the next dial: an open connection is not moved
/// under the user, and a `.onion` URL refused a moment ago works on the
/// next `/connect`.
///
/// A bare `/tor` reports rather than switching. The mode alone is a claim
/// about the machine, so the report also probes the SOCKS port: `/set tor
/// on` on a box with no Tor used to look successful, and the next daemon
/// dial or swap was where that turned out not to be true.
///
/// Turning Tor on starts a proxy when none is answering — the mode is
/// useless without one, and the app that just asked for Tor is the right
/// place to supply it. See [`tor::start_local`] for what it tries.
pub(super) fn set_tor(ctx: &Ctx, app: &mut App, value: Option<&str>) {
    let socks = tor::socks_addr();
    let Some(value) = value else {
        let mode = match app.tor {
            tor::Mode::Off => "tor off — daemons dial direct".to_string(),
            tor::Mode::On => {
                format!("tor on via {socks} — onion daemons through it, clearnet direct")
            }
            tor::Mode::Only => format!("tor only via {socks} — clearnet daemons refused"),
        };
        toast(ctx, format!("{mode} — /tor on|off|only"));
        if app.tor != tor::Mode::Off {
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let started = Instant::now();
                let (level, msg) = match tor::reachable().await {
                    Ok(()) => (
                        Severity::Ok,
                        format!(
                            "tor socks {socks}: accepting connections ({} ms)",
                            started.elapsed().as_millis()
                        ),
                    ),
                    // The report is also where a missing proxy is fixed.
                    Err(_) => {
                        shared
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .tor_state
                            .starting = true;
                        let start = tor::start_local().await;
                        shared
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .tor_state
                            .starting = false;
                        match start {
                            Ok(msg) => (Severity::Ok, msg),
                            Err(e) => (Severity::Err, e),
                        }
                    }
                };
                shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .say(level, msg);
            });
        }
        return;
    };
    match tor::Mode::parse(value) {
        Some(m) => match tor::set_mode(m) {
            Ok(()) => {
                app.tor = m;
                toast(
                    ctx,
                    match m {
                        tor::Mode::Off => "tor off — onion daemons refused".to_string(),
                        tor::Mode::On => {
                            format!("tor via {socks} — onion daemons through it, clearnet direct")
                        }
                        tor::Mode::Only => {
                            format!("tor only via {socks} — clearnet daemons refused")
                        }
                    },
                );
                if m == tor::Mode::Off {
                    // Only a proxy this app spawned is recorded, so a
                    // system Tor or one the user runs stays up.
                    let shared = ctx.shared.clone();
                    ctx.rt.spawn(async move {
                        let (level, msg) = match tor::stop_local().await {
                            Ok(Some(pid)) => (
                                Severity::Info,
                                format!("stopped tor (pid {pid}) — this app started it"),
                            ),
                            Ok(None) => (
                                Severity::Info,
                                format!("tor left running — this app did not start the proxy at {socks}"),
                            ),
                            Err(e) => (Severity::Err, e),
                        };
                        shared.lock().unwrap_or_else(|e| e.into_inner()).say(level, msg);
                    });
                } else {
                    // The saved mode is only half the switch: a proxy has to
                    // be there for it to mean anything.
                    start_tor(ctx, false);
                }
            }
            Err(e) => toast_err(ctx, &e),
        },
        None => toast_err(ctx, "usage: /tor on|off|only"),
    }
}

/// Bring a local Tor up off the event loop and report how it went.
///
/// `quiet_if_up` is the launch case: a proxy that already answers — the
/// system service, Tor Browser, another terminal — is the expected state,
/// so it needs no notice. From `/tor on` the answer is worth saying either
/// way, because it is the reply to the command. [`tor::start_local`] is
/// what actually tries, and a proxy that already answers is left alone.
pub(super) fn start_tor(ctx: &Ctx, quiet_if_up: bool) {
    ctx.shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .tor_state
        .starting = true;
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        if quiet_if_up && tor::reachable().await.is_ok() {
            shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .tor_state
                .starting = false;
            return;
        }
        let (level, msg) = match tor::start_local().await {
            Ok(msg) => (Severity::Ok, msg),
            Err(e) => (Severity::Err, e),
        };
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.tor_state.starting = false;
        sh.say(level, msg);
    });
}

/// Keep the Node pane's Tor line current.
///
/// The state is measured off the event loop: a draw only reads it, and a
/// SOCKS probe per frame would be a connect every 100ms for a line that
/// changes every few seconds.
/// Keep `/local`'s service row live without ever calling `systemctl` from
/// the event loop: a user manager that stops answering would freeze the TUI
/// with the terminal still in raw mode, and Ctrl+C would not be read.
pub(super) fn spawn_local_service_poll(ctx: &Ctx) {
    let shared = ctx.shared.clone();
    let stop = ctx.stop.clone();
    ctx.rt.spawn(async move {
        loop {
            let network = shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .local_service_network
                .clone();
            if let Some(network) = network {
                let asked = network.clone();
                let state = tokio::task::spawn_blocking(move || local::service_state(&asked))
                    .await
                    .unwrap_or_default();
                let start_details = {
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    // A pane closed while the answer was in flight needs no
                    // update; the row will be refreshed on the next visit.
                    if sh.local_service_network.is_some() {
                        sh.local_service = state;
                        sh.local_service_for = Some(network.clone());
                    }
                    // A unit answers the same RPC a child does, so the pane
                    // gets the same numbers from its `get_info`. Everything
                    // that reads them lives in `local_poll`, which needs to be
                    // started here because a service has no launch handle.
                    let start = sh.local_service_network.is_some()
                        && state.active
                        && sh.local.is_none()
                        && !sh.local_service_detail;
                    if start {
                        sh.local_service_detail = true;
                    }
                    start
                };
                if start_details {
                    tokio::spawn(local_poll(
                        shared.clone(),
                        local::rpc_url(&network),
                        network,
                        stop.clone(),
                        LocalSource::Service,
                    ));
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(tui::SERVICE_REFRESH) => {}
                _ = stop.wait() => break,
            }
        }
    });
}

pub(super) fn spawn_tor_poll(ctx: &Ctx) {
    let shared = ctx.shared.clone();
    let stop = Arc::clone(&ctx.stop);
    ctx.rt.spawn(async move {
        loop {
            if stop.requested() {
                break;
            }
            let mode = tor::mode();
            let (up, bootstrap) = if mode == tor::Mode::Off {
                (None, None)
            } else {
                let up = tor::reachable().await.is_ok();
                (Some(up), tor::bootstrap())
            };
            {
                let mut sh = lock_shared(&shared);
                sh.tor_state.up = up;
                sh.tor_state.bootstrap = bootstrap;
            }
            tokio::select! {
                _ = tokio::time::sleep(TOR_POLL) => {}
                _ = stop.wait() => break,
            }
        }
    });
}

/// `/fee [level]`: the priority the next quote and send are built at. It
/// is a preference, so it works before a wallet is open — nothing about
/// it needs keys, and choosing it early is the point. Bare `/fee` opens
/// the picker; a named level applies straight away.
pub(super) fn set_fee_level(ctx: &Ctx, app: &mut App, arg: Option<&str>) {
    let Some(a) = arg else {
        app.open_fee_picker();
        return;
    };
    match FeeLevel::from_name(a) {
        Some(level) => apply_fee_level(ctx, app, level),
        None => toast_err(ctx, "usage: /fee [low|normal|elevated|priority]"),
    }
}

/// Keep the highlighted priority from the picker.
pub(super) fn fee_enter(ctx: &Ctx, app: &mut App) {
    if let Some(level) = app.take_fee_picker() {
        apply_fee_level(ctx, app, level);
    }
}

pub(super) fn apply_fee_level(ctx: &Ctx, app: &mut App, level: FeeLevel) {
    // A screen already showing a quoted fee paid for the old level; keep
    // the two from disagreeing by dropping the quote.
    let quoted = app.send_confirm.take().is_some();
    app.send_prebuilt = None;
    app.fee_level = level;
    save_fee_level(level);
    toast(
        ctx,
        format!(
            "fee priority: {}{}",
            level.name(),
            if quoted {
                " — review the send again"
            } else {
                ""
            }
        ),
    );
}
