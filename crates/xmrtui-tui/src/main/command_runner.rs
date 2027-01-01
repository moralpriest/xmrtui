use super::*;

/// Run a parsed slash command. Returns true to quit.
pub(super) fn run_command(ctx: &Ctx, app: &mut App, c: cmd::Parsed) -> bool {
    app.prompt.clear();
    app.menu_sel = 0;
    match c {
        cmd::Parsed::Send {
            amount,
            dest,
            from,
            multi,
        } => {
            if let Some(spec) = from.as_deref() {
                match wallet::SendSource::parse(spec) {
                    Ok(s) => {
                        app.s_from = match s {
                            wallet::SendSource::Aggregate => String::new(),
                            s => s.label(),
                        };
                    }
                    Err(e) => {
                        toast_err(ctx, e);
                        return false;
                    }
                }
            } else if !multi && (amount.is_some() || dest.is_some()) {
                app.s_from.clear();
            }
            if let Some(a) = amount {
                app.s_amount = a;
            }
            if let Some(d) = dest {
                app.s_addr = d;
            }
            // A typed send is not a sweep, even if the last one was.
            app.sweeping = false;
            app.sweep_below = None;
            app.sweep_tx = None;
            app.set_pane(Pane::Send);
            if multi {
                // `/send +`: a batch is opened rather than guessed at
                // from a syntax nobody would remember.
                app.open_multi_send();
            } else if !app.s_amount.is_empty() && !app.s_addr.is_empty() {
                // A non-default fiat quote is fetched between frames; keep
                // the filled form up until it arrives instead of refusing a
                // valid amount just because the rate is still in flight.
                let pending = price::detect_currency(&app.s_amount)
                    .filter(|ccy| {
                        !app
                            .send_quote_for(&app.s_amount)
                            .is_some_and(|q| q.currency.eq_ignore_ascii_case(ccy))
                    })
                    .map(str::to_uppercase);
                if let Some(ccy) = pending {
                    app.focus = Some(tui::Focus::SAddr);
                    app.note(
                        Severity::Info,
                        format!("fetching XMR/{ccy} price — enter when it arrives"),
                    );
                } else {
                    send_review(ctx, app);
                }
            } else {
                app.focus = Some(tui::Focus::SAddr);
            }
        }
        cmd::Parsed::SweepUsage => toast_err(
            ctx,
            "usage: /sweep <address> [below <xmr>] [tx <txid>] [from <source>] — empties the wallet or one address",
        ),
        cmd::Parsed::Outputs => app.set_pane(Pane::Outputs),
        cmd::Parsed::Account { action, label } => account_cmd(ctx, app, action, label),
        cmd::Parsed::Local => app.set_pane(Pane::Local),
        cmd::Parsed::MinerPool { addr } => {
            app.set_pane(Pane::Miner);
            app.miner_pool = addr.clone();
            {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.miner_pool = addr.clone();
            }
            if let Some(pool) = addr {
                toast(
                    ctx,
                    format!("miner pool set to {pool} — press enter to mine"),
                );
            } else {
                toast(ctx, "miner set to solo mode — press enter to mine");
            }
        }
        cmd::Parsed::Miner { threads } => {
            app.set_pane(Pane::Miner);
            if let Some(n) = threads
                .as_deref()
                .and_then(|t| t.parse::<usize>().ok())
                .filter(|n| *n > 0)
            {
                app.miner_threads = n;
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.miner_threads = n;
            }
        }
        cmd::Parsed::Service { action } => run_service(ctx, app.network_name().to_string(), action),
        cmd::Parsed::Bootstrap { action, ticket } => run_bootstrap(ctx, app, action, ticket),
        cmd::Parsed::Watch { action, arg1, arg2 } => {
            run_watch(ctx, app, action, arg1, arg2);
        }
        cmd::Parsed::Check {
            txid,
            tx_key,
            address,
        } => check_tx_proof(ctx, app, txid, tx_key, address),
        cmd::Parsed::CheckUsage => toast_err(
            ctx,
            "usage: /check <txid> <tx key> <address> — p in a send copies all three",
        ),
        cmd::Parsed::Donate { amount } => app.open_donate_card(amount.as_deref()),
        cmd::Parsed::Sweep {
            dest,
            below,
            tx,
            from,
        } => {
            // The bound is parsed here, where the network is known and a
            // usage message can be shown; the core takes piconero.
            let below = match below.as_deref() {
                None => None,
                Some(xmr) => match wallet::parse_xmr(xmr) {
                    Ok(p) if p > 0 => Some(p),
                    _ => {
                        toast_err(
                            ctx,
                            "usage: /sweep <address> [below <xmr>] [tx <txid>] [from <source>]",
                        );
                        return false;
                    }
                },
            };
            let tx = match tx.as_deref() {
                None => None,
                Some(raw) => {
                    let s = raw.trim().trim_start_matches("0x");
                    let mut bytes = [0u8; 32];
                    if s.len() != 64
                        || !s.chars().all(|c| c.is_ascii_hexdigit())
                        || hex::decode_to_slice(s, &mut bytes).is_err()
                    {
                        toast_err(ctx, "tx must be a 64-character hex txid");
                        return false;
                    }
                    Some(bytes)
                }
            };
            let source = match from.as_deref() {
                None => wallet::SendSource::Aggregate,
                Some(spec) => match wallet::SendSource::parse(spec) {
                    Ok(s) => s,
                    Err(e) => {
                        toast_err(ctx, e);
                        return false;
                    }
                },
            };
            // Clear the batch form first: a sweep has one destination and
            // no amount, so rows left over from a `/send +` are not part
            // of it.
            app.s_multi = false;
            app.s_rows = vec![tui::SendRow::default()];
            app.s_row = 0;
            app.s_amount.clear();
            app.s_addr = dest;
            app.send_confirm = None;
            app.send_prebuilt = None;
            app.set_pane(Pane::Send);
            // After `set_pane`, which drops sweep mode when it changes
            // panes.
            app.sweeping = true;
            app.sweep_below = below;
            app.sweep_tx = tx;
            app.s_from = match source {
                wallet::SendSource::Aggregate => String::new(),
                s => s.label(),
            };
            let network = ctx.shared.lock().unwrap_or_else(|e| e.into_inner()).network;
            if wallet::addr_valid(network, &app.s_addr) {
                send_review(ctx, app);
            } else {
                app.focus = Some(tui::Focus::SAddr);
            }
        }
        cmd::Parsed::Receive { arg } => match arg.as_deref() {
            // A word picks what to show; a number picks one of the
            // addresses that already exist — handed out here, or one the
            // chain shows from a CLI wallet, which is how an old address
            // gets reused. An index that exists nowhere is refused rather
            // than shown: an address on screen reads as one you can
            // paste, and that one would be handed out later.
            Some(a) if a.eq_ignore_ascii_case("new") || a.eq_ignore_ascii_case("next") => {
                issue_subaddress(ctx, app, false);
            }
            Some(a) if a.eq_ignore_ascii_case("main") => {
                app.receive_index = Some(0);
                app.set_pane(Pane::Receive);
            }
            Some(a) => match a.parse::<u32>() {
                Ok(n) if n <= app.view.known => {
                    app.receive_index = Some(n);
                    app.set_pane(Pane::Receive);
                }
                Ok(_) => toast_err(
                    ctx,
                    format!(
                        "no address {} — /receive new hands out 0/{}",
                        app.view.known + 1,
                        app.view.known + 1
                    ),
                ),
                Err(_) => toast_err(ctx, "usage: /receive [new|main|<index>]"),
            },
            None => app.set_pane(Pane::Receive),
        },
        // `/request` and `a` are one surface: the argument only prefills
        // the card, so there is no way to set an amount nobody looked at.
        cmd::Parsed::Request { amount } => app.open_request_card(amount.as_deref()),
        cmd::Parsed::Swap => {
            app.set_pane(Pane::Swap);
            // The pair is what the rest of the pane hangs on, and Enter on
            // a side opens its list, so the cursor starts there; the
            // amount is reached by Tab and is where Enter quotes.
            app.focus = Some(tui::Focus::SwFrom);
            swap_load_assets(ctx, app);
        }
        cmd::Parsed::Connect { arg } => match arg.as_deref() {
            Some("local") => launch_local(ctx, app.network_name().to_string(), true),
            Some(a) => {
                let url = node_auth::adopt(&nodes::resolve(app.network_idx, a));
                let url = connect_daemon(ctx, app, url);
                app.node_url = url;
            }
            None => {
                app.set_pane(Pane::Node);
                app.node_sel = 0;
            }
        },
        cmd::Parsed::Network { arg } => network_cmd(ctx, app, arg),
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
        cmd::Parsed::Sound { cue } => sound_cmd(ctx, app, cue.as_deref()),
        cmd::Parsed::Fiat { arg } => fiat_cmd(ctx, app, arg.as_deref()),
        cmd::Parsed::Stealth { arg } => stealth_cmd(ctx, app, arg.as_deref()),
        cmd::Parsed::Set { key, value } => apply_set(ctx, app, &key, &value),
        cmd::Parsed::Tor { arg } => set_tor(ctx, app, arg.as_deref()),
        cmd::Parsed::Sort { key, dir } => {
            let key = match key.as_deref() {
                Some(k) => match tui::HistSort::from_arg(k) {
                    Some(k) => Some(k),
                    None => {
                        toast_err(
                            ctx,
                            "usage: /sort [date|amount|fiat|address|direction] [asc|desc]",
                        );
                        app.prompt.clear();
                        return false;
                    }
                },
                None => None,
            };
            let desc = match dir.as_deref().map(str::to_lowercase).as_deref() {
                Some("asc") | Some("oldest") | Some("lowest") => Some(false),
                Some("desc") | Some("newest") | Some("highest") => Some(true),
                Some(_) => {
                    toast_err(ctx, "direction is asc or desc");
                    app.prompt.clear();
                    return false;
                }
                None => None,
            };
            let msg = app.sort_cmd(key, desc);
            toast(ctx, msg);
        }
        cmd::Parsed::Fee { arg } => set_fee_level(ctx, app, arg.as_deref()),
        cmd::Parsed::Note { text } => note_selected(ctx, app, &text),
        cmd::Parsed::Name { text } => name_address(ctx, app, &text),
        cmd::Parsed::Find { text } => find_history(ctx, app, &text),
        cmd::Parsed::Contact { rest } => contact_cmd(ctx, app, &rest),
        cmd::Parsed::Export { path } => export_csv_cmd(ctx, path),
        cmd::Parsed::Backup { path } => backup_wallet_cmd(ctx, path),
        cmd::Parsed::KeyImages { action, path } => key_images_cmd(ctx, action, path),
        cmd::Parsed::Copy => copy_key(ctx, app),
        cmd::Parsed::Password => app.open_password_change(),
        cmd::Parsed::Seed => app.open_seed_card(),
        cmd::Parsed::Keys => export_keys_cmd(ctx, app),
        cmd::Parsed::Lock => lock_wallet(ctx, app),
        cmd::Parsed::Close => close_wallet(ctx, app),
        cmd::Parsed::Save => save_now(ctx),
        cmd::Parsed::Rescan { height } => rescan(ctx, height),
        cmd::Parsed::UnlockMode(cmd::UnlockModeCmd::Open, name) => {
            switch_wallet(ctx, app, name)
        }
        cmd::Parsed::UnlockMode(_, _) => toast_err(ctx, "close the wallet first — /close"),
        // The file being deleted or renamed may be the one the wallet is
        // writing to; lock first, so nothing is saved over the change.
        cmd::Parsed::WalletDelete { .. } | cmd::Parsed::WalletRename { .. } => {
            toast_err(ctx, "lock the wallet first — /lock")
        }
        cmd::Parsed::Update { action } => run_update_cmd(ctx, action.as_deref()),
        cmd::Parsed::Debug { clear } => open_debug(app, clear),
        cmd::Parsed::Quit => return true,
    }
    false
}

pub(super) fn network_cmd(ctx: &Ctx, app: &mut App, arg: Option<String>) {
    if app.unlocked {
        toast(
            ctx,
            format!("on {} — reopen wallet to switch", app.network_name()),
        );
        app.prompt.clear();
        return;
    }
    let Some(arg) = arg else {
        app.open_network_picker();
        return;
    };
    let target = match arg.to_lowercase().as_str() {
        "mainnet" | "main" => 0usize,
        "stagenet" | "stage" => 1,
        "testnet" | "test" => 2,
        _ => {
            app.note(Severity::Err, "usage: /network mainnet|stagenet|testnet");
            app.prompt.clear();
            return;
        }
    };
    apply_network(ctx, app, target, app.network_idx);
    app.prompt.clear();
}

pub(super) fn network_enter(ctx: &Ctx, app: &mut App) {
    if let Some((chosen, origin)) = app.take_network_picker() {
        apply_network(ctx, app, chosen, origin);
    }
}

pub(super) fn apply_network(ctx: &Ctx, app: &mut App, target: usize, before: usize) {
    app.network_idx = target.min(2);
    // A local node runs one chain, so a network change is the one case where
    // a running child cannot follow: stop it instead of leaving a mainnet
    // node under a stagenet screen. Its data stays, so switching back and
    // starting again resumes where it left off.
    if app.network_idx != before {
        let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        let was = sh.local.is_some();
        sh.local = None;
        sh.local_cancel = sh.local_starting;
        sh.local_tip = None;
        sh.local_info = None;
        sh.local_rate = 0.0;
        sh.local_log.clear();
        sh.local_error = None;
        if was {
            sh.say(
                Severity::Info,
                "local node stopped — it synced another network; its chain is kept",
            );
        }
    }
}
