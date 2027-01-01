use super::*;

/// `/rescan <height|date>`: move the scan cursor back and read from there.
/// Existing outputs are kept (ingest de-duplicates), so this can only
/// find more, never lose a balance.
///
/// A date is resolved to a height over the daemon (`YYYY-MM-DD`, UTC), the
/// same lookup a restore uses. It backs off one day so a transaction on
/// the local Nov 28 is found whatever the machine's offset is: the cost
/// is a few thousand extra blocks, the cost of missing the block is the
/// payment this command exists to recover.
pub(super) fn rescan(ctx: &Ctx, arg: Option<String>) {
    let Some(raw) = arg else {
        toast_err(ctx, "usage: /rescan <height|YYYY-MM-DD>");
        return;
    };
    // Copy-pasted heights come with separators.
    let cleaned = raw.replace(['_', ',', ' '], "");
    if let Ok(height) = cleaned.parse::<u64>() {
        rescan_height(ctx, height);
        return;
    }
    let Some(ts) = wallet::date_to_unix(raw.trim()) else {
        toast_err(ctx, format!("not a block height or date: {raw}"));
        return;
    };
    rescan_date(ctx, raw.trim().to_string(), ts);
}

/// The numeric path: range-check against the tip, then move the cursor.
pub(super) fn rescan_height(ctx: &Ctx, height: u64) {
    let (wallet, tip) = {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        (sh.wallet.clone(), sh.tip)
    };
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    if tip > 0 && height > tip {
        toast_err(
            ctx,
            format!(
                "height {height} is past the tip ({}) — nothing to scan",
                theme::num(tip)
            ),
        );
        return;
    }
    let Ok(mut w) = wallet.try_lock() else {
        toast_err(ctx, "wallet busy scanning — try again");
        return;
    };
    w.rescan_from(height);
    match save(&w) {
        Ok(()) => toast(
            ctx,
            format!(
                "rescanning from {} — balance updates as blocks come in",
                theme::num(height)
            ),
        ),
        Err(e) => toast_err(ctx, format!("rescan set, but save failed: {e}")),
    }
}

/// The date path: one binary search over block headers, then the same
/// cursor move. Runs off the UI thread because the search is ~20 requests.
pub(super) fn rescan_date(ctx: &Ctx, date: String, ts: u64) {
    let (url, tip) = {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        (sh.daemon_url.clone(), sh.tip)
    };
    if ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .is_none()
    {
        toast_err(ctx, "open a wallet first");
        return;
    }
    if url.is_empty() || tip == 0 {
        toast_err(
            ctx,
            "connect a daemon first — a date is resolved from block times",
        );
        return;
    }
    toast(ctx, format!("{date}: looking up the block height…"));
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let found = wallet::height_for_timestamp(&url, tip, ts.saturating_sub(86_400)).await;
        // Read the wallet out before the let-else: a guard held in the
        // scrutinee would still be alive in the else block, and locking
        // the same mutex there would deadlock this task.
        let wallet = shared.lock().unwrap_or_else(|e| e.into_inner()).wallet.clone();
        let Some(wallet) = wallet else {
            // Locked while the search ran: the height is useless now, and
            // saying so beats moving a cursor nobody owns.
            lock_shared(&shared).say(
                Severity::Err,
                format!("{date}: wallet locked, rescan skipped"),
            );
            return;
        };
        match found {
            Ok(height) => {
                let mut w = wallet.lock().await;
                w.rescan_from(height);
                let saved = save(&w);
                drop(w);
                let mut sh = lock_shared(&shared);
                match saved {
                    Ok(()) => sh.say(
                        Severity::Info,
                        format!(
                            "rescanning {date} from {} (a day of margin) — balance updates as blocks come in",
                            theme::num(height)
                        ),
                    ),
                    Err(e) => sh.say(
                        Severity::Err,
                        format!("rescan set, but save failed: {e}"),
                    ),
                }
            }
            Err(e) => lock_shared(&shared).say(Severity::Err, format!("{date}: {e}")),
        }
    });
}

/// Hand out the next subaddress and show it on the receive pane.
///
/// Nothing is derived twice or sent anywhere: the address is a function of
/// the wallet's keys, so naming the index is what creates it. The cursor
/// is saved at once — a payer told `0/3` has to be told the same thing
/// tomorrow, and the next payer must not get it.
pub(super) fn issue_subaddress(ctx: &Ctx, app: &mut App, stay: bool) {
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
    let before = w.subaddress_lookahead;
    let (account, minor) = w.new_subaddress();
    let widened = w.subaddress_lookahead != before;
    let addr = w.address_for(Some((account, minor))).unwrap_or_default();
    let label = wallet::sub_label(Some((account, minor)));
    let msg = match save(&w) {
        Ok(()) if widened => {
            format!("{label} ready — re-reading the chain for the wider range")
        }
        Ok(()) => format!("{label} ready to receive"),
        Err(e) => format!("{label} ready, but saving failed: {e}"),
    };
    app.receive_index = Some(minor);
    app.view.issued = w.issued_subaddresses();
    app.view.known = app.view.known.max(minor);
    app.view.receive_address = addr;
    drop(w);
    if stay {
        // Issued from the swap pane: the field already borrows the
        // receive pane's selection, so the new address appears there. A
        // typed address would hide it, so it makes way for the choice.
        app.swap.payout_addr.clear();
    } else {
        app.set_pane(Pane::Receive);
    }
    toast(ctx, msg);
}

/// `r` on the receive pane, `^R` in a swap: open the prompt with the
/// command typed, ready for the name.
///
/// Both surfaces name whichever address is selected, so the command line
/// is the one place the text is entered. A field has to give the keys
/// back, or the name would be typed into the payout address.
pub(super) fn name_subaddress_prompt(ctx: &Ctx, app: &mut App) {
    let shown = app.receive_shown();
    if shown == 0 {
        toast_err(
            ctx,
            if app.view.known == 0 {
                "no subaddress yet — n hands one out"
            } else {
                "the main address takes no name — ↓ to a subaddress first"
            },
        );
        return;
    }
    let current = app.view.labels.get(&(0, shown)).cloned();
    app.begin_name(shown, current.as_deref());
}
