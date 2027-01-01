use super::*;

/// `/find [text]`: narrow the activity list to rows whose columns or note
/// contain the text. A bare `/find` clears it, and so does the first esc
/// on the dashboard.
pub(super) fn find_history(ctx: &Ctx, app: &mut App, text: &str) {
    let q = text.trim();
    // Filtering is an activity-list gesture wherever it is typed from:
    // landing on the pane it filters beats saying "look at the dashboard".
    app.set_pane(Pane::Balance);
    if q.is_empty() {
        app.hist_filter = None;
        toast(ctx, "filter cleared");
        return;
    }
    app.hist_filter = Some(q.to_string());
    app.hist_sel = 0;
    toast(ctx, format!("filter: {} · esc clears", theme::clip(q, 24)));
}

/// `/contact [add <name> <address> | rm <name> | list]`.
///
/// The name is every word before the address, so `alice smith` is one
/// contact rather than a name and a destination. Bare `/contact` opens
/// the picker, which is also `^O` from the send and receive panes.
pub(super) fn contact_cmd(ctx: &Ctx, app: &mut App, rest: &str) {
    let network = nodes::network_of(app.network_idx);
    let rest = rest.trim();
    let mut words = rest.split_whitespace();
    match words.next() {
        None | Some("list") => app.open_contact_picker(),
        Some("add") => {
            let body = rest["add".len()..].trim();
            let Some((name, address)) = body.rsplit_once(char::is_whitespace) else {
                toast_err(ctx, "usage: /contact add <name> <address>");
                return;
            };
            match contacts::add(network, name.trim(), address.trim()) {
                Ok(c) => {
                    app.reload_contacts();
                    let fp = address_fingerprint(&c.address).unwrap_or_default();
                    toast(
                        ctx,
                        format!("{} saved · {fp}", theme::clip(&c.name, contacts::NAME_MAX)),
                    );
                }
                Err(e) => toast_err(ctx, e),
            }
        }
        Some(k @ ("rm" | "remove" | "delete")) => {
            let name = rest[k.len()..].trim();
            match contacts::remove(network, name) {
                Ok(c) => {
                    app.reload_contacts();
                    toast(ctx, format!("{} removed", theme::clip(&c.name, 40)));
                }
                Err(e) => toast_err(ctx, e),
            }
        }
        Some(_) => toast_err(
            ctx,
            "usage: /contact [list | add <name> <address> | rm <name>]",
        ),
    }
}

/// Enter in the contact picker: the address is copied, and on the send
/// pane it also becomes the destination. A contact is a payee, so that is
/// the field the choice belongs in; anywhere else copying is the only
/// honest use of someone else's address.
pub(super) fn contact_enter(ctx: &Ctx, app: &mut App) {
    let Some(c) = app.take_contact_picker() else {
        toast_err(ctx, "no contacts yet — /contact add <name> <address>");
        return;
    };
    copy_osc52(&c.address);
    let fp = address_fingerprint(&c.address).unwrap_or_default();
    if app.pane == Pane::Send {
        if app.s_multi {
            let row = app.s_row.min(app.s_rows.len().saturating_sub(1));
            app.s_rows[row].addr = c.address;
        } else {
            app.s_addr = c.address;
        }
        // A quote was built from the previous destination.
        app.send_confirm = None;
        app.send_prebuilt = None;
        app.focus = Some(tui::Focus::SAddr);
        toast(ctx, format!("{} → to · {fp}", theme::clip(&c.name, 24)));
    } else {
        toast(ctx, format!("copied {} · {fp}", theme::clip(&c.name, 24)));
    }
}

/// Enter in the new-contact form: save name → address for this network.
/// A bad address leaves the form open on the address field so it can be
/// fixed rather than retyped; the list behind it is reloaded on success.
pub(super) fn submit_contact_add(ctx: &Ctx, app: &mut App) {
    let network = nodes::network_of(app.network_idx);
    let (name, addr) = {
        let Some(form) = app.contact_add.as_ref() else {
            return;
        };
        (form.name.trim().to_string(), form.addr.trim().to_string())
    };
    if name.is_empty() {
        app.focus = Some(tui::Focus::ContactName);
        toast_err(ctx, "enter a name for the contact");
        return;
    }
    match contacts::add(network, &name, &addr) {
        Ok(c) => {
            app.cancel_contact_add();
            app.reload_contacts();
            let fp = address_fingerprint(&c.address).unwrap_or_default();
            toast(
                ctx,
                format!("{} saved · {fp}", theme::clip(&c.name, contacts::NAME_MAX)),
            );
        }
        Err(e) => {
            app.focus = Some(tui::Focus::ContactAddr);
            toast_err(ctx, e);
        }
    }
}

/// `/note [text]`: a memo on the selected transaction. Blank clears it.
/// Written through the wallet lock and saved at once — a note that only
/// lived until the next redraw would be a lie; the file is where it lives.
pub(super) fn note_selected(ctx: &Ctx, app: &App, text: &str) {
    let Some(row) = app.selected_tx() else {
        toast_err(ctx, "open an activity row first — enter on the list");
        return;
    };
    let hash = row.tx_hash.clone();
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    let Ok(mut w) = wallet.try_lock() else {
        toast_err(ctx, "wallet busy scanning — try again");
        return;
    };
    if !w.set_note(&hash, text) {
        toast_err(ctx, format!("no transaction {}", theme::clip(&hash, 16)));
        return;
    }
    let msg = if text.trim().is_empty() {
        "note cleared".to_string()
    } else {
        format!("note: {}", theme::clip(text.trim(), 40))
    };
    match save(&w) {
        Ok(()) => toast(ctx, msg),
        Err(e) => toast_err(ctx, format!("note set, but save failed: {e}")),
    }
}

/// Enter in the request card: the typed amount becomes the pane's
/// request, or clears it when the field is empty (which is the undo).
///
/// The number is parsed by the same helper a send uses, so a comma and an
/// overflow are refused here rather than becoming a QR nobody can pay,
/// and the card stays open with the reason rather than closing on a
/// request it did not set.
pub(super) fn submit_request(ctx: &Ctx, app: &mut App) {
    let text = app
        .request_card
        .as_ref()
        .map(|c| c.amount.trim().to_string())
        .unwrap_or_default();
    if text.is_empty() {
        app.recv_amount = None;
        app.cancel_request_card();
        toast(
            ctx,
            "payment request cleared — the QR is the plain address again",
        );
        return;
    }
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
        Ok(p) if p > 0 => {
            app.recv_amount = Some(p);
            app.cancel_request_card();
            toast(
                ctx,
                format!(
                    "requesting {} XMR — c copies the link",
                    wallet::format_xmr_short(p)
                ),
            );
        }
        Ok(_) => app.note(
            Severity::Err,
            "an amount above zero, or an empty field to clear",
        ),
        Err(e) => app.note(Severity::Err, format!("amount: {e}")),
    }
}

/// `/name [text]`: name the address the receive pane is showing.
///
/// The pane is what "this address" means — walking it with ↓ and then
/// naming is how a person points at one. A bare `/name` clears, which is
/// the undo. The name is saved right away because it is the only copy:
/// the seed regenerates the addresses, never what they were called.
pub(super) fn name_address(ctx: &Ctx, app: &mut App, text: &str) {
    let shown = app.receive_shown();
    if shown == 0 {
        let msg = if app.view.known == 0 {
            "no subaddress yet — press n to hand one out"
        } else {
            "the main address takes no name — ↓ to a subaddress first"
        };
        toast_err(ctx, msg);
        return;
    }
    name_subaddress(ctx, app, shown, text);
}

/// Enter in the inline editor: save what was typed against the address
/// the editor was opened on, which may have moved out of view since.
pub(super) fn commit_name(ctx: &Ctx, app: &mut App) {
    if let Some((index, text)) = app.take_name() {
        name_subaddress(ctx, app, index, &text);
    } else if let Some((key_image, text)) = app.take_output_name() {
        name_output(ctx, app, key_image, &text);
    }
}

/// `r` on `/outputs`: name the highlighted coin in place. The buffer is
/// the name, so the table row is what is being edited.
pub(super) fn rename_output(ctx: &Ctx, app: &mut App) {
    let Some(row) = app.view.outputs.get(app.out_sel).cloned() else {
        toast_err(ctx, "no output selected");
        return;
    };
    app.begin_output_name(row.key_image, Some(&row.label));
}

/// Enter after `r` on `/outputs`: write the name and save, the same way a
/// freeze is saved. Clearing the text removes the name.
pub(super) fn name_output(ctx: &Ctx, app: &mut App, key_image: [u8; 32], text: &str) {
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    let Ok(mut w) = wallet.try_lock() else {
        toast_err(ctx, "wallet busy scanning — try again");
        return;
    };
    if let Err(e) = w.set_output_label(key_image, text) {
        toast_err(ctx, e);
        return;
    }
    let name = w.output_label(&key_image).map(str::to_string);
    let msg = match &name {
        Some(n) => format!("coin named {n}"),
        None => "coin name cleared".to_string(),
    };
    match save(&w) {
        Ok(()) => {
            // The next refresh rebuilds from the wallet; the row is shown
            // as saved before that, so the name does not blink away.
            if let Some(row) = app
                .view
                .outputs
                .iter_mut()
                .find(|o| o.key_image == key_image)
            {
                row.label = name.unwrap_or_default();
            }
            toast(ctx, msg)
        }
        Err(e) => toast_err(ctx, format!("name set, but save failed: {e}")),
    }
}

pub(super) fn name_subaddress(ctx: &Ctx, app: &mut App, shown: u32, text: &str) {
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    let Ok(mut w) = wallet.try_lock() else {
        toast_err(ctx, "wallet busy scanning — try again");
        return;
    };
    if let Err(e) = w.set_label(Some((0, shown)), text) {
        toast_err(ctx, e);
        return;
    }
    let name = w.label_of(Some((0, shown))).map(str::to_string);
    // The frame rebuilds from the wallet, but the pane switches now: the
    // name is only useful where the address is on screen. From the swap
    // pane the name is shown right there, so that pane stays open.
    app.view.labels = w.labels.clone();
    if app.pane != Pane::Swap {
        app.set_pane(Pane::Receive);
    }
    let msg = match &name {
        Some(n) => format!("sub {shown} named {n}"),
        None => format!("sub {shown} name cleared"),
    };
    match save(&w) {
        Ok(()) => toast(ctx, msg),
        Err(e) => toast_err(ctx, format!("name set, but save failed: {e}")),
    }
}

/// Enter in the `/password` card.
///
/// The current password is proved by decrypting the file inside
/// `change_password`, so a typo leaves it exactly as it was. The rewrite
/// runs on a blocking task so the UI stays responsive while the KDF and
/// file write complete.
pub(super) fn submit_password_change(ctx: &Ctx, app: &mut App) {
    let Some(pw) = app.pw_change.as_ref() else {
        return;
    };
    if pw.current.is_empty() {
        app.focus = Some(tui::Focus::PwCurrent);
        app.note(Severity::Err, "current password required");
        return;
    }
    if pw.new.is_empty() {
        app.focus = Some(tui::Focus::PwNew);
        app.note(Severity::Err, "new password required");
        return;
    }
    if pw.new.as_str() != pw.confirm.as_str() {
        app.focus = Some(tui::Focus::PwConfirm);
        app.note(Severity::Err, "the new passwords do not match");
        return;
    }
    let (current, new): (Zeroizing<String>, Zeroizing<String>) =
        (pw.current.clone(), pw.new.clone());
    let wallet = lock_shared(&ctx.shared).wallet.clone();
    let Some(wallet) = wallet else {
        app.cancel_password_change();
        toast_err(ctx, "open a wallet first");
        return;
    };
    app.note(Severity::Info, "re-encrypting wallet…");
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let wallet_for_op = Arc::clone(&wallet);
        let result = tokio::task::spawn_blocking(move || {
            let mut w = wallet_for_op.blocking_lock();
            change_password(&mut w, &current, &new)
                .map(|()| "password changed — the file is re-encrypted".to_string())
        })
        .await
        .unwrap_or_else(|_| Err("password change cancelled".to_string()));
        let mut sh = lock_shared(&shared);
        if sh
            .wallet
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, &wallet))
        {
            sh.pw_change_result = Some(result);
        }
    });
}

/// Enter in the `/seed` card.
///
/// The password is proved by decrypting the file, so a typo is a message
/// rather than a seed. Once the words are up the card only waits to be
/// put down, and Enter (like esc) does that.
pub(super) fn submit_seed(ctx: &Ctx, app: &mut App) {
    if app.seed_words.is_some() {
        app.cancel_seed_card();
        return;
    }
    let Some(card) = app.seed_card.as_ref() else {
        return;
    };
    if card.password.is_empty() {
        app.focus = Some(tui::Focus::SeedPassword);
        app.note(Severity::Err, "the file password is required");
        return;
    }
    let typed = card.password.clone();
    let (wallet, identity) = {
        let sh = lock_shared(&ctx.shared);
        (sh.wallet.clone(), sh.wallet_identity.clone())
    };
    let Some(wallet) = wallet else {
        app.cancel_seed_card();
        toast_err(ctx, "open a wallet first");
        return;
    };
    if let Some(id) = identity {
        app.note(Severity::Info, "checking password…");
        let shared = ctx.shared.clone();
        ctx.rt.spawn(async move {
            let file = id.file;
            let pw = typed;
            let check =
                tokio::task::spawn_blocking(move || wallet::check_password_path(&file, &pw))
                    .await
                    .unwrap_or_else(|_| Err("password check cancelled".to_string()));
            // Derive the mnemonic ONLY after the file password verifies.
            let result = match check {
                Err(_) => Err("that is not the file password".to_string()),
                Ok(()) => id.keys.mnemonic(),
            };
            let mut sh = lock_shared(&shared);
            if sh
                .wallet
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, &wallet))
            {
                sh.seed_result = Some(result);
            }
        });
        return;
    }
    // Fallback when `wallet_identity` is absent: read the file path, verify
    // off the UI thread, and only derive the mnemonic after verification passes.
    app.note(Severity::Info, "checking password…");
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let file = wallet.lock().await.file.clone();
        let pw = typed;
        let check = tokio::task::spawn_blocking(move || wallet::check_password_path(&file, &pw))
            .await
            .unwrap_or_else(|_| Err("password check cancelled".to_string()));
        let result = match check {
            Err(_) => Err("that is not the file password".to_string()),
            Ok(()) => {
                let w = wallet.lock().await;
                w.keys.mnemonic()
            }
        };
        let mut sh = lock_shared(&shared);
        if sh
            .wallet
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, &wallet))
        {
            sh.seed_result = Some(result);
        }
    });
}

/// `c` in the `/seed` card: the words on screen, as one spaced line the
/// way they are written down.
///
/// The toast names the copy without repeating a single word — the frame
/// already shows them, and a status line that lingers is a bad place for
/// a secret. The clipboard is, though, so the message says so.
pub(super) fn copy_seed(ctx: &Ctx, app: &mut App) {
    let Some(words) = app.seed_words.clone() else {
        return;
    };
    copy_words(ctx, app, &words);
}

/// Put `words` on the terminal clipboard via OSC52 and schedule the event
/// loop to clear it again after 30 seconds. Shared by the `/seed` card and
/// the post-create backup gate.
pub(super) fn copy_words(ctx: &Ctx, app: &mut App, words: &str) {
    copy_osc52(words);
    app.arm_clipboard_clear();
    toast(
        ctx,
        "copied the 25 words (OSC52) — will auto-clear the clipboard in 30s",
    );
}

/// `f` on `/outputs`: freeze or thaw the highlighted coin.
///
/// Freezing is wallet state, so it is written to the file at once. The
/// pick, if there was one, is dropped: a frozen coin cannot fund the send
/// it was picked for, and leaving it picked would fail at review with a
/// message about a state the screen no longer shows.
pub(super) fn apply_account_picker(ctx: &Ctx, app: &mut App) {
    let Some(choice) = app.take_account_picker() else {
        return;
    };
    match choice {
        Some(idx) => account_cmd(ctx, app, Some(idx.to_string()), None),
        None => account_cmd(ctx, app, Some("new".to_string()), None),
    }
}

/// `/keys`: open the password prompt before revealing private view/spend keys.
pub(super) fn export_keys_cmd(ctx: &Ctx, app: &mut App) {
    if lock_shared(&ctx.shared).wallet.is_none() {
        toast_err(ctx, "open a wallet first");
        return;
    }
    app.open_keys_card();
}

/// Enter on the `/keys` password prompt: prove the file password via
/// `spawn_blocking(check_password_path)` before revealing `KeysCard`.
pub(super) fn submit_keys(ctx: &Ctx, app: &mut App) {
    if app.keys_card.is_some() {
        app.cancel_keys_card();
        return;
    }
    let Some(auth) = app.keys_auth.as_ref() else {
        return;
    };
    if auth.password.is_empty() {
        app.focus = Some(tui::Focus::KeysPassword);
        app.note(Severity::Err, "the file password is required");
        return;
    }
    let typed = auth.password.clone();
    let (wallet, identity) = {
        let sh = lock_shared(&ctx.shared);
        (sh.wallet.clone(), sh.wallet_identity.clone())
    };
    let Some(wallet) = wallet else {
        app.cancel_keys_card();
        toast_err(ctx, "open a wallet first");
        return;
    };
    app.note(Severity::Info, "checking password…");
    let shared = ctx.shared.clone();
    if let Some(id) = identity {
        ctx.rt.spawn(async move {
            let file = id.file;
            let pw = typed;
            let check =
                tokio::task::spawn_blocking(move || wallet::check_password_path(&file, &pw))
                    .await
                    .unwrap_or_else(|_| Err("password check cancelled".to_string()));
            let result = match check {
                Err(_) => Err("that is not the file password".to_string()),
                Ok(()) => Ok(tui::KeysCard {
                    address: id.keys.main_address(id.network),
                    view_hex: id.keys.view_hex(),
                    spend_hex: (!id.keys.is_view_only()).then(|| id.keys.spend_hex()),
                }),
            };
            let mut sh = lock_shared(&shared);
            if sh
                .wallet
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, &wallet))
            {
                sh.keys_result = Some(result);
            }
        });
        return;
    }
    ctx.rt.spawn(async move {
        let file = wallet.lock().await.file.clone();
        let pw = typed;
        let check = tokio::task::spawn_blocking(move || wallet::check_password_path(&file, &pw))
            .await
            .unwrap_or_else(|_| Err("password check cancelled".to_string()));
        let result = match check {
            Err(_) => Err("that is not the file password".to_string()),
            Ok(()) => {
                let w = wallet.lock().await;
                Ok(tui::KeysCard {
                    address: w.address(),
                    view_hex: w.keys.view_hex(),
                    spend_hex: (!w.keys.is_view_only()).then(|| w.keys.spend_hex()),
                })
            }
        };
        let mut sh = lock_shared(&shared);
        if sh
            .wallet
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, &wallet))
        {
            sh.keys_result = Some(result);
        }
    });
}

pub(super) fn account_cmd(ctx: &Ctx, app: &mut App, action: Option<String>, label: Option<String>) {
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    let Ok(mut w) = wallet.try_lock() else {
        toast_err(ctx, "wallet busy scanning — try again");
        return;
    };
    match action.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None => {
            let cur = w.active_account;
            let rows: Vec<tui::AccountRow> = w
                .accounts()
                .into_iter()
                .map(|i| tui::AccountRow {
                    index: i,
                    label: w.account_label(i).map(str::to_string),
                    balance: if i == 0 {
                        w.balance()
                    } else {
                        w.account_balance(i)
                    },
                })
                .collect();
            drop(w);
            app.open_account_picker(rows, cur);
        }
        Some("new") => {
            let idx = w.create_account(label.as_deref());
            let _ = save(&w);
            let name = w
                .account_label(idx)
                .map(|l| format!(" ({l})"))
                .unwrap_or_default();
            toast(ctx, format!("created & switched to account #{idx}{name}"));
        }
        Some("name") | Some("label") => {
            let cur = w.active_account;
            let text = label.unwrap_or_default();
            w.set_account_label(cur, &text);
            let _ = save(&w);
            if text.trim().is_empty() {
                toast(ctx, format!("cleared label on account #{cur}"));
            } else {
                toast(ctx, format!("account #{cur} named {}", text.trim()));
            }
        }
        Some("delete") | Some("del") | Some("rm") => {
            let target = match label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(s) => match s.parse::<u32>() {
                    Ok(idx) => idx,
                    Err(_) => {
                        toast_err(ctx, "usage: /account delete [N]");
                        return;
                    }
                },
                None => w.active_account,
            };
            if target == 0 {
                toast_err(ctx, "cannot delete primary account #0");
                return;
            }
            if w.account_balance(target) > 0 {
                toast_err(
                    ctx,
                    format!("account #{target} still has a balance — sweep or move funds first"),
                );
                return;
            }
            let acct_label = w.account_label(target).map(str::to_string);
            drop(w);
            app.open_delete_account_card(target, acct_label);
        }
        Some(other) => match other.parse::<u32>() {
            Ok(idx) => {
                w.switch_account(idx);
                let name = w
                    .account_label(idx)
                    .map(|l| format!(" ({l})"))
                    .unwrap_or_default();
                toast(ctx, format!("switched to account #{idx}{name}"));
            }
            Err(_) => {
                toast_err(
                    ctx,
                    "usage: /account [N | new <label> | name <label> | delete [N]]",
                );
            }
        },
    }
}

pub(super) fn submit_delete_account(ctx: &Ctx, app: &mut App) {
    let Some(card) = app.delete_account_card.as_ref() else {
        return;
    };
    if card.password.is_empty() {
        app.focus = Some(tui::Focus::DeleteAccountPassword);
        app.note(Severity::Err, "the file password is required");
        return;
    }
    let account = card.account;
    let typed = card.password.clone();
    let (wallet, identity) = {
        let sh = lock_shared(&ctx.shared);
        (sh.wallet.clone(), sh.wallet_identity.clone())
    };
    let Some(wallet) = wallet else {
        app.cancel_delete_account_card();
        toast_err(ctx, "open a wallet first");
        return;
    };
    app.note(Severity::Info, "checking password…");
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let file = match identity {
            Some(id) => id.file,
            None => wallet.lock().await.file.clone(),
        };
        let pw_ok = tokio::task::spawn_blocking(move || wallet::check_password_path(&file, &typed))
            .await
            .is_ok_and(|r| r.is_ok());
        let result = if !pw_ok {
            Err("that is not the file password".to_string())
        } else {
            let mut w = wallet.lock().await;
            match w.delete_account(account) {
                Ok(()) => {
                    let _ = save(&w);
                    Ok(format!("deleted account #{account}"))
                }
                Err(e) => Err(e),
            }
        };
        let mut sh = lock_shared(&shared);
        if sh
            .wallet
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, &wallet))
        {
            sh.delete_account_result = Some(result);
        }
    });
}

pub(super) fn freeze_output(ctx: &Ctx, app: &mut App) {
    let Some(row) = app.view.outputs.get(app.out_sel).cloned() else {
        toast_err(ctx, "no output selected");
        return;
    };
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    let Ok(mut w) = wallet.try_lock() else {
        toast_err(ctx, "wallet busy scanning — try again");
        return;
    };
    let freeze = !w.is_frozen(&row.key_image);
    w.set_frozen(row.key_image, freeze);
    let saved = save(&w);
    drop(w);
    if freeze {
        app.out_picked.remove(&row.key_image);
    }
    match saved {
        Ok(()) => toast(
            ctx,
            format!(
                "{} {} XMR{}",
                if freeze { "froze" } else { "thawed" },
                wallet::format_xmr(row.amount),
                if freeze {
                    " — automatic sends and sweeps leave it alone"
                } else {
                    ""
                }
            ),
        ),
        Err(e) => toast_err(
            ctx,
            format!("changed in memory, but the file was not saved: {e}"),
        ),
    }
}

/// `s` on `/outputs`: add or remove the highlighted coin from the next
/// send's input set. Picking is session state, not wallet state, so
/// nothing is written.
pub(super) fn pick_output(ctx: &Ctx, app: &mut App) {
    let Some(row) = app.view.outputs.get(app.out_sel).cloned() else {
        toast_err(ctx, "no output selected");
        return;
    };
    if row.frozen {
        toast_err(ctx, "that coin is frozen — press f to thaw it first");
        return;
    }
    let unpicked = app.out_picked.remove(&row.key_image);
    if !unpicked {
        app.out_picked.insert(row.key_image);
    }
    let picked = app.picked_key_images();
    if picked.is_empty() {
        toast(ctx, "no coins picked — sends choose automatically");
        return;
    }
    let total: u64 = app
        .view
        .outputs
        .iter()
        .filter(|o| app.out_picked.contains(&o.key_image))
        .map(|o| o.amount)
        .sum();
    toast(
        ctx,
        format!(
            "{} {} picked · {} XMR for the next send{}",
            picked.len(),
            if picked.len() == 1 { "coin" } else { "coins" },
            wallet::format_xmr(total),
            if unpicked { " (one removed)" } else { "" }
        ),
    );
}

pub(super) fn save_now(ctx: &Ctx) {
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let w = shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .wallet
            .clone();
        if let Some(w) = w {
            let w = w.lock().await;
            let msg = match save(&w) {
                Ok(()) => (Severity::Ok, "wallet saved".to_string()),
                Err(e) => (Severity::Err, format!("save: {e}")),
            };
            shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .say(msg.0, msg.1);
        }
    });
}

// --- swap ---------------------------------------------------------------
