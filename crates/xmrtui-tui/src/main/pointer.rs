use super::*;

/// Pointer events, resolved against the regions the last frame drew.
///
/// A click is translated into the same state changes the keyboard makes
/// — highlight a row, then act — rather than a second implementation of
/// each action. That is what keeps the two input paths honest: if a
/// click can send, so can Enter, and neither can do something the other
/// cannot. Nothing here can quit the app: a mis-click must never be the
/// last thing that happens.
pub(super) fn handle_mouse(ctx: &Ctx, app: &mut App, m: MouseEvent) {
    use crossterm::event::{MouseButton, MouseEventKind};
    match m.kind {
        MouseEventKind::ScrollUp => app.wheel(true),
        MouseEventKind::ScrollDown => app.wheel(false),
        MouseEventKind::Down(MouseButton::Left) => match app.click(m.column, m.row) {
            // A row in the open palette runs its command, exactly as if
            // it had been highlighted and Enter pressed.
            Some(Click::Menu) => {
                action_enter(ctx, app);
            }
            Some(Click::Account(i)) => {
                app.account_picker_goto(i);
                apply_account_picker(ctx, app);
            }
            Some(Click::Lang(i)) => {
                app.lang_picker_goto(i);
                if let Some(lang) = app.take_lang_picker() {
                    i18n::save_current();
                    toast(ctx, format!("language: {} ({})", lang.name(), lang.code()));
                }
            }
            Some(Click::Theme(i)) => {
                app.theme_picker_goto(i);
                keep_theme(ctx, app);
            }
            Some(Click::Fee(i)) => {
                app.fee_picker_goto(i);
                fee_enter(ctx, app);
            }
            Some(Click::Network(i)) => {
                app.network_picker_goto(i);
                network_enter(ctx, app);
            }
            // A currency row is the whole action: there is nothing to
            // preview, so a click that only moved the highlight would
            // need a second click to do anything.
            Some(Click::Fiat(_)) => fiat_enter(ctx, app),
            // A row in either swap list is the whole action, as Enter is:
            // the choice is taken, not just highlighted.
            Some(Click::Asset) => asset_enter(ctx, app),
            Some(Click::Payout) => payout_enter(ctx, app),
            Some(Click::FiatPin) => pin_fiat(ctx, app),
            Some(Click::FiatSort) => sort_fiat(ctx, app),
            // Picking a node dials it — the list is only there to be
            // chosen from, so a click that only moved the highlight
            // would need a second click to do anything.
            Some(Click::Node) => {
                node_enter(ctx, app);
            }
            // The lock screen's node row and the form's: both open the
            // list the same way `/nodes` does.
            Some(Click::NodeList) => open_node_list(app),
            None => {}
        },
        // Right-click is the back key: it closes the detail view, the
        // palette, or a pane, and never sends anything.
        MouseEventKind::Down(MouseButton::Right) => {
            app.close();
        }
        _ => {}
    }
}

/// Big enough to slam a selection to either end of any list.
pub(super) const PAGE_JUMP: i32 = 1_000_000;
/// A screenful of the fiat list. The picker scrolls by where the highlight
/// goes, so a page only has to be about what fits in a terminal card.
pub(super) const FIAT_PAGE: i32 = 10;

/// Split `$BROWSER` into candidate executable paths without shell expansion.
/// On Unix `$BROWSER` is a `:`-separated list (RFC / Freedesktop convention),
/// so splitting on `:` preserves spaces inside executable paths.
pub(super) fn parse_browser_env(raw: &str) -> Vec<String> {
    #[cfg(unix)]
    let entries = raw.split(':');
    #[cfg(not(unix))]
    let entries = std::iter::once(raw);
    entries
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// `o` in the transaction detail: hand the transaction to the system
/// browser. `$BROWSER` first because it is the user's stated preference,
/// then the launcher a Linux desktop and macOS each have.
///
/// The link is a convenience, never the only way to the information: the
/// hash is on screen and `c` copies it, so a machine with no browser is
/// not a machine that cannot check a transaction.
pub(super) fn open_explorer(ctx: &Ctx, app: &App) {
    if app.tor == tor::Mode::Only || tor::mode() == tor::Mode::Only {
        toast_err(
            ctx,
            "tor only mode — refusing external browser launch (c copies the hash)",
        );
        return;
    }
    let Some(h) = app.selected_tx() else {
        toast_err(ctx, "no transaction selected");
        return;
    };
    let Some(url) = tui::explorer_url(app.network_idx, &h.tx_hash) else {
        toast_err(ctx, "no explorer for this network — c copies the hash");
        return;
    };
    let mut launchers: Vec<String> = Vec::new();
    if let Ok(b) = std::env::var("BROWSER") {
        launchers.extend(parse_browser_env(&b));
    }
    launchers.push("termux-open-url".to_string());
    launchers.push("xdg-open".to_string());
    launchers.push("open".to_string());
    let mut launched = false;
    for bin in launchers {
        let Ok(mut child) = std::process::Command::new(&bin)
            .arg(&url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            continue;
        };
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        launched = true;
        break;
    }
    if launched {
        toast(ctx, "opened the explorer in the browser");
    } else {
        toast_err(
            ctx,
            "no browser launcher — c copies the hash for xmrchain.net",
        );
    }
}

/// `p` in the transaction detail: the sender's proof. A single-recipient
/// send carries its destination in the label, so the triple can be copied
/// whole; a batch can only supply the txid and key, one address per line
/// belongs to the person sending it.
pub(super) fn copy_tx_proof(ctx: &Ctx, app: &mut App) {
    let Some(h) = app.selected_tx() else {
        toast_err(ctx, "no transaction selected");
        return;
    };
    let Some(key) = h.tx_key.as_deref() else {
        toast_err(ctx, "no tx key — only a send this wallet built has one");
        return;
    };
    let net = nodes::network_of(app.network_idx);
    let dest = h
        .label
        .strip_prefix("sent to ")
        .map(str::trim)
        .filter(|addr| wallet::addr_valid(net, addr));
    let payload = match dest {
        Some(addr) => format!("{} {key} {addr}", h.tx_hash),
        None => format!("{} {key}", h.tx_hash),
    };
    let msg = match dest {
        Some(_) => "copied txid, tx key and address (auto-clears in 30s) — check it with /check",
        None => "copied txid and key (auto-clears in 30s) — add the recipient's address on each proof line",
    };
    copy_osc52(&payload);
    app.arm_clipboard_clear();
    toast(ctx, msg);
}

/// `/check <txid> <tx key> <address>`: verify a proof without the sender's
/// wallet. The chain has to answer, so this runs off the UI thread; the
/// answer is a normal notice, because the check has no state to keep.
pub(super) fn check_tx_proof(
    ctx: &Ctx,
    app: &mut App,
    txid: String,
    tx_key: String,
    address: String,
) {
    let (daemon, daemon_url, network) = {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        (sh.daemon.clone(), sh.daemon_url.clone(), sh.network)
    };
    let Some(daemon) = daemon else {
        app.note(
            Severity::Err,
            "connect a node first — checking a tx key asks the chain",
        );
        return;
    };
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let result =
            wallet::check_tx_key(&daemon, &daemon_url, &txid, &tx_key, &address, network).await;
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        match result {
            Ok(check) => {
                let when = match check.height {
                    Some(h) if check.confirmations == 1 => {
                        format!("block {h}, 1 confirmation")
                    }
                    Some(h) => format!("block {h}, {} confirmations", check.confirmations),
                    None => "still in the mempool".to_string(),
                };
                sh.say(
                    Severity::Ok,
                    format!(
                        "proof: {} XMR to that address · {when}",
                        wallet::format_xmr_short(check.amount)
                    ),
                );
            }
            Err(e) => sh.say(Severity::Err, format!("proof: {e}")),
        }
    });
}

/// `c` copies whatever the current surface is actually showing: the tx
/// hash in the activity detail, a swap deposit address, else the wallet
/// address. Guessing wrong here is worse than doing nothing, so an empty
/// surface says so instead of copying something else.
pub(super) fn copy_key(ctx: &Ctx, app: &App) {
    if !app.unlocked {
        toast_err(ctx, "no address yet — unlock first");
        return;
    }
    let text = if app.pane == Pane::Balance && app.show_tx {
        // A send this wallet built has its bytes on file, which is what a
        // wallet is expected to hand over; a payment that arrived has
        // only the hash, because the raw transaction never came here.
        app.selected_tx()
            .map(|h| h.raw.clone().unwrap_or_else(|| h.tx_hash.clone()))
    } else if app.pane == Pane::Swap {
        app.swap.trade.as_ref().map(|t| t.deposit_addr.clone())
    } else if app.pane == Pane::Receive {
        // The address on the receive pane, which is a subaddress once one
        // has been handed out: copying the main address instead would pay
        // the wrong place. With an amount asked for, the same copy is the
        // payment link the QR encodes — the number is the point of it.
        if app.recv_amount.is_some_and(|p| p > 0) {
            app.receive_request()
        } else {
            Some(app.shown_address())
        }
    } else if app.pane == Pane::Outputs {
        // A coin row is an amount and a block, not an address to paste:
        // copying the main address here would be a different thing from
        // what the screen shows.
        None
    } else {
        Some(app.view.address.clone())
    };
    match text {
        Some(t) if !t.is_empty() => {
            copy_osc52(&t);
            // Repeat both ends of an address after a copy: a clipboard
            // that quietly swapped it still has to match what is on
            // screen, and this is the line that catches the swap.
            // A payment link is fingerprinted on its address, not on the
            // whole URI: the ends of `monero:…?tx_amount=` say nothing
            // about whether the right address went to the clipboard.
            if let Some(rest) = t.strip_prefix("monero:") {
                let addr = rest.split('?').next().unwrap_or(rest);
                match address_fingerprint(addr) {
                    Some(fp) => toast(ctx, format!("copied link · {fp}")),
                    None => toast(ctx, "copied payment link (OSC52)"),
                }
            } else {
                match address_fingerprint(&t) {
                    Some(fp) => toast(ctx, format!("copied · {fp}")),
                    None => toast(ctx, "copied (OSC52)"),
                }
            }
        }
        _ => toast_err(ctx, "nothing to copy here"),
    }
}

/// `^C` on the donation card: the project's address, not the wallet's,
/// with the same fingerprint the copy toast shows everywhere else.
pub(super) fn copy_donate(ctx: &Ctx) {
    copy_osc52(tui::DONATE_ADDRESS);
    match address_fingerprint(tui::DONATE_ADDRESS) {
        Some(fp) => toast(ctx, format!("copied donation address · {fp}")),
        None => toast(ctx, "copied donation address (OSC52)"),
    }
}

/// `/donate` Enter: hand the tip to the normal send review. The card
/// chooses the destination and the amount; nothing is built here, and the
/// review's Enter is still what signs and broadcasts, so a tip is quoted
/// before it is paid.
pub(super) fn submit_donate(ctx: &Ctx, app: &mut App) {
    let Some(card) = &app.donate_card else {
        return;
    };
    if !app.unlocked {
        toast_err(ctx, "unlock a wallet first — a tip is paid from it");
        return;
    }
    let text = card.amount.trim().to_string();
    let quote = app.send_quote_for(&text).cloned();
    if let Some(ccy) = price::detect_currency(&text) {
        if quote
            .as_ref()
            .is_none_or(|p| !p.currency.eq_ignore_ascii_case(ccy))
        {
            app.note(
                Severity::Info,
                format!(
                    "fetching XMR/{} price — try again in a moment",
                    ccy.to_uppercase()
                ),
            );
            return;
        }
    }
    match App::parse_send_amount(&text, quote.as_ref()) {
        Ok(p) if p > 0 => {}
        _ => {
            toast_err(ctx, "a tip needs an amount in XMR or fiat");
            return;
        }
    }
    app.cancel_donate_card();
    app.set_pane(Pane::Send);
    app.s_addr = tui::DONATE_ADDRESS.to_string();
    app.s_amount = text;
    app.s_from.clear();
    app.sweeping = false;
    app.sweep_below = None;
    app.sweep_tx = None;
    send_review(ctx, app);
}

/// Resolve the prompt the same way everywhere: explicit args win,
/// otherwise the highlighted `/` menu match runs.
pub(super) fn resolve_prompt(app: &App) -> Option<cmd::Parsed> {
    let p = app.prompt.trim();
    if !p.starts_with('/') {
        return None;
    }
    // An exact command wins, so /exit and /quit work even when the
    // palette row is named differently. The highlight is for prefixes.
    if p.contains(' ') || cmd::parse(p).is_some() {
        return cmd::parse(p);
    }
    let matches = app.menu_matches();
    matches
        .get(app.menu_sel.min(matches.len().saturating_sub(1)))
        .and_then(|m| cmd::parse(&format!("/{}", m.name)))
}

pub(super) fn action_enter(ctx: &Ctx, app: &mut App) -> bool {
    // A typed command always wins: the palette is global, so `/quit`
    // works from inside the send form.
    if app.prompt.starts_with('/') {
        let Some(c) = resolve_prompt(app) else {
            toast_err(ctx, "unknown command");
            app.prompt.clear();
            app.menu_sel = 0;
            return false;
        };
        return if app.unlocked {
            run_command(ctx, app, c)
        } else {
            run_command_locked(ctx, app, c)
        };
    }
    if app.pane == Pane::Debug {
        debug_line(app);
        return false;
    }
    // Enter on the welcome screen either submits the unlock form that is
    // already up, or opens the wallet under the highlight. With neither,
    // it does nothing: there is nothing to submit.
    if !app.unlocked {
        if app.lock_pane == Some(Pane::Node) {
            return node_enter(ctx, app);
        }
        if app.form_open && app.prompt.trim().is_empty() {
            do_unlock(ctx, app);
        } else if !app.form_open && app.pick_wallet() {
            // Enter on the welcome list asks for the password, not the
            // name: the wallet was picked by pointing at it.
            app.clear_note();
        }
        return false;
    }
    match app.pane {
        Pane::Send => {
            if app.send_confirm.is_none() {
                send_review(ctx, app);
            } else {
                send_broadcast(ctx, app);
            }
        }
        Pane::Receive => copy_key(ctx, app),
        // Enter on the pair or on receive-to opens the list for that
        // field: the form is a set of choices, and only the amount is
        // typed. Anywhere else Enter still quotes, then creates — and the
        // amount is the form's last line, so the Enter that fetches the
        // quote is also where a Tab walk ends.
        Pane::Swap if app.asset_picker.is_none() && app.payout_picker.is_none() => {
            match app.focus {
                Some(tui::Focus::SwFrom) => {
                    swap_load_assets(ctx, app);
                    app.open_asset_picker(tui::SwapSide::Sell)
                }
                Some(tui::Focus::SwTo) => {
                    swap_load_assets(ctx, app);
                    app.open_asset_picker(tui::SwapSide::Buy)
                }
                Some(tui::Focus::SwPayout) if app.swap.to.eq_ignore_ascii_case("xmr") => {
                    app.open_payout_picker()
                }
                _ => swap_enter(ctx, app),
            }
        }
        Pane::Swap => swap_enter(ctx, app),
        Pane::Node => {
            node_enter(ctx, app);
        }
        Pane::Local => {
            local_enter(ctx, app);
        }
        Pane::Miner => {
            miner_toggle(ctx, app);
        }
        // Enter picks the highlighted coin, the same action `s` takes:
        // the two keys a list normally answers to should agree.
        Pane::Outputs => pick_output(ctx, app),
        Pane::Debug => debug_line(app),
        Pane::Balance => {
            if app.prompt.trim().is_empty() {
                if app.view.history.is_empty() {
                    toast_err(ctx, "no transactions yet");
                } else {
                    app.show_tx = !app.show_tx;
                }
            } else {
                app.note(Severity::Err, "type / for commands");
            }
        }
    }
    false
}
