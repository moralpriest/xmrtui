use super::*;

pub(super) fn do_unlock(ctx: &Ctx, app: &mut App) {
    let network = nodes::network_of(app.network_idx);
    let name = app.u_name.trim().to_string();
    let pass = app.u_password.clone();
    // Asked before the password because the answer does not depend on it:
    // create and restore both write a new file, and an existing one holds
    // keys that are not this form's to replace. The branches below still
    // check, since a file can appear between this line and the write.
    if matches!(
        app.unlock_mode,
        tui::UnlockMode::Create | tui::UnlockMode::Restore
    ) && !name.is_empty()
        && default_file(&name).exists()
    {
        say_name_taken(app);
        return;
    }
    if name.is_empty() || pass.is_empty() {
        // Land where the missing piece goes instead of just saying so.
        app.focus = Some(if name.is_empty() {
            tui::Focus::UName
        } else {
            tui::Focus::UPassword
        });
        app.note(Severity::Err, "name and password required");
        return;
    }
    let file = default_file(&name);
    let mut open_msg = "wallet open".to_string();
    let res: Result<OpenWallet, String> = match app.unlock_mode {
        tui::UnlockMode::Create => {
            if file.exists() {
                Err("wallet file exists — use open mode".to_string())
            } else {
                let seed_lang = wallet::seed_language_from_code(i18n::current().code());
                let (keys, words) = match Keys::generate_mnemonic_in(seed_lang, &app.u_passphrase) {
                    Ok(pair) => pair,
                    Err(e) => return app.note(Severity::Err, e),
                };
                // The words alone would restore a different wallet, so the
                // backup screen has to say so.
                app.backup_passphrase = !app.u_passphrase.is_empty();
                // Nothing can have been paid to a wallet that did not
                // exist, so every block up to the tip is certain to be
                // empty: start at the tip instead of replaying the chain.
                // `tip == 0` means no daemon has answered yet; the wallet
                // remembers to do this at its first connect.
                let tip = ctx.shared.lock().unwrap_or_else(|e| e.into_inner()).tip;
                let mut w = OpenWallet::new_at_tip(keys, network, tip);
                open_msg = if tip > 0 {
                    format!("new wallet — scanning from tip {}", theme::num(tip + 1))
                } else {
                    "new wallet — starts at the tip once a daemon connects".to_string()
                };
                w.file = file;
                w.password = pass;
                match save(&w) {
                    Ok(()) => {
                        app.pending_backup = Some(words);
                        Ok(w)
                    }
                    Err(e) => Err(e),
                }
            }
        }
        tui::UnlockMode::Restore => {
            // Restoring into an existing name would replace that wallet's
            // cached outputs and history with a different seed's.
            if file.exists() {
                return app.note(
                    Severity::Err,
                    "wallet file exists — use open mode, or pick another name",
                );
            }
            // Auto-detect: spaces = mnemonic, colon = legacy hex pair.
            let keys = if let Some(view_hex) = app.u_seed.trim().strip_prefix("viewonly:") {
                match Keys::from_view_only_hex(view_hex) {
                    Ok(k) => k,
                    Err(e) => {
                        app.note(Severity::Err, e);
                        return;
                    }
                }
            } else if app.u_seed.contains(':') {
                // A raw key pair is already the offset spend key, so a
                // passphrase here would be silently ignored — say so.
                if !app.u_passphrase.is_empty() {
                    return app.note(
                        Severity::Err,
                        "a spend/view key pair has no passphrase — clear it to restore",
                    );
                }
                match Keys::from_pair_hex(&app.u_seed) {
                    Ok(k) => k,
                    Err(e) => return app.note(Severity::Err, e),
                }
            } else {
                match Keys::from_seed_words_with_passphrase(&app.u_seed, &app.u_passphrase) {
                    Ok(k) => k,
                    Err(e) => return app.note(Severity::Err, e),
                }
            };
            // A height, a date or a txid. Only the height is usable
            // before a daemon exists; the other two become a hint that is
            // resolved on connect, before the first block is fetched.
            let typed = app.u_height.trim().to_string();
            let mut hint = String::new();
            let restore = if typed.is_empty() {
                // What this machine already learned about the address is
                // free and exact; genesis is days of scanning.
                match wallet::indexed_restore_height(&keys.main_address(network)) {
                    Some(h) => h,
                    None => {
                        // Deliberately an error with an escape hatch: a
                        // blank field must not silently start a week-long
                        // scan. `0` means "all of it".
                        return app.note(
                            Severity::Err,
                            "no restore height — type one, a date, a txid, or 0 for all",
                        );
                    }
                }
            } else {
                match wallet::parse_restore_start(&typed) {
                    Ok(wallet::RestoreStart::Height(h)) => h,
                    Ok(wallet::RestoreStart::Hint(_)) => {
                        hint = typed;
                        0
                    }
                    Err(e) => return app.note(Severity::Err, e),
                }
            };
            open_msg = if hint.is_empty() {
                format!("wallet open — scanning from {}", theme::num(restore))
            } else {
                "wallet open — resolving restore height…".to_string()
            };
            let mut w = OpenWallet::new(keys, network, restore);
            w.scanned = restore;
            w.start_hint = hint;
            w.file = file;
            w.password = pass;
            match save(&w) {
                Ok(()) => Ok(w),
                Err(e) => Err(e),
            }
        }
        tui::UnlockMode::Open => open_locked(&file, &pass, Some(network)),
    };
    match res {
        Ok(mut w) => {
            // One-time migration of any legacy plaintext `~/.xmrtui/swaps`
            // orders into the encrypted `.xmrw` wallet file, removing the
            // plaintext file from disk.
            let legacy = swap::take_legacy_plaintext_orders();
            if !legacy.is_empty() && swap::swap_save_enabled() {
                for order in legacy {
                    swap::upsert_saved_order(&mut w.swap_history, order);
                }
                let _ = wallet::save(&w);
            }
            let swap_history = if swap::swap_save_enabled() {
                w.swap_history.clone()
            } else {
                Vec::new()
            };
            let resumed_swap = swap_history
                .iter()
                .find(|o| !o.status.done())
                .map(|o| o.to_trade());
            let addr = w.address();
            let opened = w.file.clone();
            let (daemon_url, daemon_net) = {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.network = network;
                sh.wallet_identity = Some(WalletIdentity {
                    file: w.file.clone(),
                    keys: w.keys.clone(),
                    network: w.network,
                });
                sh.swap_history = swap_history.clone();
                if sh.swap_trade.is_none() {
                    sh.swap_trade = resumed_swap;
                }
                sh.wallet = Some(Arc::new(tokio::sync::Mutex::new(w)));
                sh.pending_file = Some(opened);
                sh.say(Severity::Ok, open_msg);
                (sh.daemon_url.clone(), sh.daemon_net.clone())
            };
            app.swap.history = swap_history;
            app.swap.history_open = false;
            app.swap.history_sel = 0;
            app.unlocked = true;
            app.last_input = Instant::now();
            app.view.address = addr;
            app.form_open = false;
            app.focus = None;
            app.prompt.clear();
            app.clear_note();
            zeroize::Zeroize::zeroize(&mut *app.u_password);
            zeroize::Zeroize::zeroize(&mut *app.u_passphrase);
            zeroize::Zeroize::zeroize(&mut *app.u_seed);
            // A lock drops the wallet, and the scan task reading it
            // returns rather than spin. Reconnecting the daemon is what
            // starts a fresh one — which is also what an unlock of a
            // wallet that never had a node needs, once one is typed in.
            // A typed URL wins, then a node dialled already this session,
            // then the one saved for this network — so the first unlock
            // scans without a `/connect` in between. A saved node that is
            // down is reported by the connect that tries it; nothing is
            // silently swapped for a public node the person did not pick.
            let net = app.network_name().to_lowercase();
            let typed = node_auth::adopt(app.u_daemon.trim());
            app.u_daemon = typed.clone();
            let url = if !typed.is_empty() {
                typed
            } else if !daemon_url.is_empty() && daemon_net == net {
                daemon_url
            } else {
                load_node(&net).unwrap_or_default()
            };
            let url = node_auth::adopt(&url);
            app.node_url = url.clone();
            // The last node on this network may be the local child, which
            // is not running until the start below. Dialling its port
            // first would only report "connection refused", so that start
            // is what connects it.
            let local_url = local::rpc_url(&net);
            let saved_local = !url.is_empty() && url == local_url;
            let forced = ctx.local_on_open.swap(false, Ordering::SeqCst);
            let declined = ctx
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .local_declined;
            let start_local = local_auto_plan(
                forced,
                ctx.local_off,
                app.local_auto,
                declined,
                saved_local,
                local::has_chain(&net),
            );
            if (!saved_local || !start_local) && !url.is_empty() {
                connect_daemon(ctx, app, url.clone());
            }
            // With a remote to keep, the local node starts behind it and
            // the wallet switches at tip parity; with no remote, or the
            // local one saved, it is dialled as soon as its RPC answers.
            if start_local {
                launch_local(
                    ctx,
                    app.network_name().to_string(),
                    url.is_empty() || saved_local,
                );
            }
        }
        Err(e) => app.note(Severity::Err, e),
    }
}

/// A wallet name is a file name, not a path: it becomes
/// `~/.xmrtui/wallets/<name>.xmrw`, so a separator or `..` would reach
/// outside that directory.
pub(super) fn wallet_name_ok(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

/// `/rm <name>`. The name opens the confirmation card, and the card asks
/// for the file password: a wallet file is the only copy of those keys on
/// the machine, so pointing at a row and pressing Enter is too cheap a way
/// to lose it.
pub(super) fn wallet_delete(app: &mut App, name: Option<String>) {
    let Some(name) = name else {
        app.note(
            Severity::Err,
            "usage: /rm <name> — or press d on the shelf to point at one",
        );
        return;
    };
    if !wallet_name_ok(&name) || !app.wallet_files.contains(&name) {
        app.note(Severity::Err, format!("no wallet named {name}"));
        return;
    }
    app.open_delete_wallet_card(name);
}

/// Enter on the wallet-file card: check the file password against the
/// encrypted file, then delete or rename it. A wrong or empty password
/// leaves the file and the card alone.
pub(super) fn submit_wallet_file(app: &mut App) {
    let Some(card) = app.wallet_file_card.as_ref() else {
        return;
    };
    if card.password.is_empty() {
        app.focus = Some(tui::Focus::WalletFilePassword);
        app.note(Severity::Err, "the file password is required");
        return;
    }
    let name = card.name.clone();
    let action = card.action.clone();
    let typed = card.password.clone();
    let file = wallet::default_file(&name);
    if wallet::check_password_path(&file, &typed).is_err() {
        app.note(Severity::Err, "that is not the file password");
        return;
    }
    match action {
        WalletFileAction::Delete => match std::fs::remove_file(&file) {
            Ok(()) => {
                app.cancel_wallet_file_card();
                app.refresh_wallets();
                app.note(Severity::Ok, format!("deleted {name}"));
            }
            Err(e) => app.note(Severity::Err, format!("delete failed: {e}")),
        },
        WalletFileAction::Rename { to } => {
            let target = wallet::default_file(&to);
            // A file that appeared while the card was open is still not
            // this rename's to replace.
            if target.exists() {
                app.note(Severity::Err, format!("{to} already exists"));
                return;
            }
            match std::fs::rename(&file, &target) {
                Ok(()) => {
                    if app.u_name == name {
                        app.u_name = to.clone();
                    }
                    app.cancel_wallet_file_card();
                    app.refresh_wallets();
                    app.note(Severity::Ok, format!("renamed {name} to {to}"));
                }
                Err(e) => app.note(Severity::Err, format!("rename failed: {e}")),
            }
        }
    }
}

/// `/rename <old> <new>`. Refused while a wallet is open (see
/// `run_command`), so the file is not the one a save is aimed at. The
/// card asks for the source wallet's file password before moving it.
pub(super) fn wallet_rename(app: &mut App, from: Option<String>, to: Option<String>) {
    let (Some(from), Some(to)) = (from, to) else {
        app.note(Severity::Err, "usage: /rename <old> <new>");
        return;
    };
    if !wallet_name_ok(&to) {
        app.note(Severity::Err, format!("not a wallet name: {to}"));
        return;
    }
    if !app.wallet_files.contains(&from) {
        app.note(Severity::Err, format!("no wallet named {from}"));
        return;
    }
    // A rename onto an existing file would replace its keys with no
    // prompt at all: the target has to be free.
    if app.wallet_files.contains(&to) {
        app.note(Severity::Err, format!("{to} already exists"));
        return;
    }
    app.open_rename_wallet_card(from, to);
}

/// Drop the open wallet from `Shared`: clear the cards that describe money
/// in flight, save if the wallet is free, and return its name. `forget_file`
/// also clears `pending_file` (closing to the wallet list); locking keeps
/// it for the unlock form.
pub(super) fn release_wallet(ctx: &Ctx, forget_file: bool) -> Option<String> {
    let (file, wallet) = {
        let mut sh = lock_shared(&ctx.shared);
        sh.bump_gen();
        if let Some(control) = sh.miner_control.take() {
            control.stop();
        }
        sh.miner_gen += 1;
        sh.miner_running = false;
        sh.miner_workers_alive = 0;
        sh.miner_phase.clear();
        let wallet = sh.wallet.take();
        sh.wallet_identity = None;
        sh.swap_history.clear();
        sh.swap_trade = None;
        let file = sh.pending_file.clone();
        if forget_file {
            sh.pending_file = None;
        }
        // A quoted send, transient notifications, and a live swap all
        // describe wallet state in flight; none belongs on a screen that
        // no longer has the keys.
        sh.paid = None;
        sh.sent = false;
        sh.send_draft = None;
        sh.send_error = None;
        sh.resolved_openalias = None;
        sh.swap_rate = None;
        sh.swap_trade = None;
        sh.swap_msg.clear();
        sh.seed_result = None;
        sh.keys_result = None;
        sh.delete_account_result = None;
        sh.pw_change_result = None;
        (file, wallet)
    };
    // The last chance to keep what the scan applied. Not a wait: a batch
    // holds the wallet, and the scan loop's timed checkpoint covers it.
    if let Some(w) = &wallet {
        if let Ok(w) = w.try_lock() {
            let _ = save(&w);
        }
    }
    drop(wallet);
    file.as_ref()
        .and_then(|f| f.file_stem())
        .and_then(|s| s.to_str())
        .map(str::to_string)
}

/// A wallet created moments ago has its seed on screen and nowhere else.
/// Locking or closing would hide the only copy, so the gate stays until
/// the seed is written down.
pub(super) fn seed_gate_holds(app: &App) -> bool {
    app.pending_backup.is_some()
}

/// Drop the wallet and put the unlock form back. The name is kept (in
/// `Shared.pending_file`) so reopening is one password away from the
/// same wallet; the password itself is not kept, because unlocking is
/// what derives the keys again.
pub(super) fn lock_wallet(ctx: &Ctx, app: &mut App) {
    if !app.unlocked || seed_gate_holds(app) {
        return;
    }
    if app.clipboard_clear_at.take().is_some() {
        copy_osc52("");
    }
    let name = release_wallet(ctx, false);
    app.lock(name);
    lock_shared(&ctx.shared).say(
        Severity::Info,
        "wallet locked — enter the password to continue",
    );
}

/// Drop the wallet and return to the wallet list: the same release as
/// locking, but no unlock form is left up, so the next step can be another
/// wallet or the same one picked from the shelf.
pub(super) fn close_wallet(ctx: &Ctx, app: &mut App) {
    if !app.unlocked || seed_gate_holds(app) {
        return;
    }
    if app.clipboard_clear_at.take().is_some() {
        copy_osc52("");
    }
    let name = release_wallet(ctx, true);
    app.close_wallet(name);
    lock_shared(&ctx.shared).say(Severity::Info, "wallet closed — pick a wallet or type /");
}

// --- daemon + scan -----------------------------------------------------
