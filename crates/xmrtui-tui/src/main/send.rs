use super::*;

pub(super) fn send_review(ctx: &Ctx, app: &mut App) {
    // A sweep is a send whose amount the wallet solves, so it shares the
    // review screen and nothing else: quoting it needs the inputs, not
    // the typed amount the send path refuses to do without.
    if app.sweeping {
        sweep_review(ctx, app);
        return;
    }
    app.clear_note();
    let (wallet, network) = {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        (sh.wallet.clone(), sh.network)
    };
    let Some(w_arc) = wallet else {
        app.note(Severity::Err, "no wallet");
        return;
    };
    if let Ok(w) = w_arc.try_lock() {
        if w.keys.is_view_only() {
            app.note(Severity::Err, "watch-only wallet — cannot spend");
            return;
        }
    }
    let source = match app.send_source() {
        Ok(s) => s,
        Err(e) => {
            app.note(Severity::Err, e);
            return;
        }
    };
    // Every row is parsed before anything is built, so a batch is either
    // wholly reviewable or refused with the row that is wrong — never
    // half-priced. Nothing here needs the wallet, so a typo is reported
    // now instead of after waiting for a scanning batch.
    let request = app.send_request();
    let mut payments: Vec<(MoneroAddress, u64)> = Vec::with_capacity(request.len());
    let mut total: u64 = 0;
    for (idx, (addr_s, amount_s)) in request.iter().enumerate() {
        let dest = match MoneroAddress::from_str(network, addr_s) {
            Ok(a) => a,
            Err(_) => {
                if xmrtui_core::openalias::looks_like_openalias(addr_s) {
                    let row = app.s_multi.then_some(idx);
                    resolve_openalias_async(ctx, app, addr_s.clone(), row, network);
                    return;
                }
                app.note(Severity::Err, "bad address (wrong network?)");
                return;
            }
        };
        // Fiat amounts (`$50`) convert at the quote the title shows;
        // the same helper the form validates with, so what previewed
        // is what is priced.
        let quote = app.send_quote_for(amount_s).cloned();
        let amount = match tui::App::parse_send_amount(amount_s, quote.as_ref()) {
            Ok(a) if a > 0 => a,
            Err(e) => {
                app.note(Severity::Err, format!("bad amount: {e}"));
                return;
            }
            _ => {
                app.note(Severity::Err, "bad amount");
                return;
            }
        };
        payments.push((dest, amount));
        total = total.saturating_add(amount);
    }
    if payments.is_empty() {
        app.note(Severity::Err, "no recipients");
        return;
    }
    // The fee is not arithmetic — it is the weight of a real build times
    // the node's rate for the chosen priority, and building needs decoys
    // over the network. So the review is quoted in the worker and the
    // confirm screen shows it when it arrives; nothing is signed until
    // Enter is pressed again.
    let priority = app.fee_level;
    // The coins picked on `/outputs` fund exactly this quote. Empty means
    // the send picks for itself, which is the normal case.
    let picked = app.picked_key_images();
    // The footer, not the pane note: the note has no one to clear it if
    // the quote fails, and a stale "quoting…" under the fields would read
    // as work still in progress.
    lock_shared(&ctx.shared).say(Severity::Info, "quoting the fee…");
    app.focus = None;
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let (wallet, daemon, tip) = {
            let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            (sh.wallet.clone(), sh.daemon.clone(), sh.tip)
        };
        let (Some(wallet), Some(daemon)) = (wallet, daemon) else {
            send_failed(&shared, "no wallet/daemon");
            return;
        };
        // The scan holds this lock only while it applies a batch, never
        // across the fetch, so a send that lands during one waits for the
        // batch instead of failing with a busy wallet the user has no way
        // to clear.
        let w = wallet.lock().await;
        // Signing against a provisional balance picks an input set that
        // can miss an old output entirely: the broadcast fails, or the
        // change reads wrong afterwards. Refuse until the backfill joins
        // up.
        if w.is_partial() {
            send_failed(
                &shared,
                "still backfilling history — balance is provisional, retry when synced",
            );
            return;
        }
        if let Err(e) = w.validate_send_source(source) {
            send_failed(&shared, e);
            return;
        }
        let own = w.address();
        let own_source = source.address().and_then(|i| w.address_for(Some(i)));
        if payments.iter().any(|(a, _)| {
            let s = a.to_string();
            s == own || own_source.as_deref() == Some(s.as_str())
        }) {
            send_failed(&shared, "refusing self-send (change handles that)");
            return;
        }
        let cands: Vec<u64> = if picked.is_empty() {
            w.outputs
                .iter()
                .filter(|o| {
                    !o.spent
                        && source.matches_tag(o.subaddress_tag())
                        && !w.is_frozen(&o.key_image)
                        && o.seen_height + wallet::UNLOCK_WINDOW <= tip
                })
                .map(|o| o.amount)
                .collect()
        } else {
            // Resolve the picks now so a stale one is reported before a
            // build, not as a confusing sign error.
            match wallet::picked_indexes(&w, &picked, tip) {
                Ok(idxs) => {
                    if idxs
                        .iter()
                        .any(|&i| !source.matches_tag(w.outputs[i].subaddress_tag()))
                    {
                        send_failed(
                            &shared,
                            format!(
                                "a picked output is not on {} — pick coins on that address or clear the source",
                                source.label()
                            ),
                        );
                        return;
                    }
                    idxs.iter().map(|&i| w.outputs[i].amount).collect()
                }
                Err(e) => {
                    send_failed(&shared, e);
                    return;
                }
            }
        };
        if cands.is_empty() {
            let msg = if source == wallet::SendSource::Aggregate {
                "no unlocked outputs (10-block lock, or all frozen)".to_string()
            } else {
                format!(
                    "no unlocked outputs on {} (10-block lock, or all frozen)",
                    source.label()
                )
            };
            send_failed(&shared, msg);
            return;
        }
        // The build may use every unlocked output, not just the first
        // two, so the quick balance check sums them all.
        let inputs_sum: u64 = cands.iter().sum();
        if inputs_sum <= total {
            send_failed(
                &shared,
                if picked.is_empty() {
                    "amount exceeds unlocked balance"
                } else {
                    "the picked outputs cannot cover this amount"
                },
            );
            return;
        }
        let quote = draft_send_from(
            &daemon,
            &w,
            &payments,
            tip,
            priority.priority(),
            (!picked.is_empty()).then_some(picked.as_slice()),
            source,
        )
        .await;
        drop(w);
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        match quote {
            Ok(draft) => {
                let q = draft.estimate;
                sh.send_draft = Some((
                    tui::SendConfirm {
                        request,
                        recipients: payments.iter().map(|(a, n)| (a.to_string(), *n)).collect(),
                        total: q.total,
                        inputs_sum: q.inputs_sum,
                        n_inputs: q.n_inputs,
                        fee: q.fee,
                        change: q.change,
                        priority,
                        sweep: false,
                        sweep_tx: None,
                        sweep_below: None,
                        picked_inputs: picked.len(),
                        source,
                    },
                    draft,
                ))
            }
            Err(e) => {
                let msg = format!("cannot quote a fee: {e}");
                sh.send_error = Some(msg.clone());
                sh.say(Severity::Err, msg);
            }
        }
    });
}

/// Price a sweep: every unlocked output (or every output at or below the
/// bound) to one address, with no change. The only input is the
/// destination, so this is a much shorter path than [`send_review`].
pub(super) fn sweep_review(ctx: &Ctx, app: &mut App) {
    app.clear_note();
    let (wallet, network) = {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        (sh.wallet.clone(), sh.network)
    };
    let Some(w_arc) = wallet else {
        app.note(Severity::Err, "no wallet");
        return;
    };
    if let Ok(w) = w_arc.try_lock() {
        if w.keys.is_view_only() {
            app.note(Severity::Err, "watch-only wallet — cannot spend");
            return;
        }
    }
    let source = match app.send_source() {
        Ok(s) => s,
        Err(e) => {
            app.note(Severity::Err, e);
            return;
        }
    };
    let sweep_tx = app.sweep_tx;
    let dest_s = app.s_addr.trim().to_string();
    let dest = match MoneroAddress::from_str(network, &dest_s) {
        Ok(a) => a,
        Err(_) => {
            if xmrtui_core::openalias::looks_like_openalias(&dest_s) {
                resolve_openalias_async(ctx, app, dest_s, None, network);
                return;
            }
            app.note(Severity::Err, "bad address (wrong network?)");
            return;
        }
    };
    let request = app.send_request();
    let priority = app.fee_level;
    let below = app.sweep_below;
    lock_shared(&ctx.shared).say(Severity::Info, "pricing the sweep…");
    app.focus = None;
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let (wallet, daemon, tip) = {
            let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            (sh.wallet.clone(), sh.daemon.clone(), sh.tip)
        };
        let (Some(wallet), Some(daemon)) = (wallet, daemon) else {
            send_failed(&shared, "no wallet/daemon");
            return;
        };
        // Wait for a scanning batch rather than calling the wallet busy:
        // the lock is only held while a batch is applied.
        let w = wallet.lock().await;
        if let Err(e) = w.validate_send_source(source) {
            send_failed(&shared, e);
            return;
        }
        // Sweeping to yourself pays a fee to move coins between your own
        // outputs; the change address already does that for free.
        let dest_str = dest.to_string();
        let own_source = source.address().and_then(|i| w.address_for(Some(i)));
        if dest_str == w.address() || own_source.as_deref() == Some(dest_str.as_str()) {
            send_failed(&shared, "refusing to sweep to this wallet's address");
            return;
        }
        if w.is_partial() {
            send_failed(
                &shared,
                "still backfilling history — a sweep now could miss an old output",
            );
            return;
        }
        let quote = match sweep_tx {
            Some(tx) => {
                wallet::draft_sweep_tx_from(
                    &daemon,
                    &w,
                    dest,
                    &tx,
                    tip,
                    priority.priority(),
                    source,
                )
                .await
            }
            None => {
                wallet::draft_sweep_from(&daemon, &w, dest, tip, priority.priority(), below, source)
                    .await
            }
        };
        drop(w);
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        match quote {
            Ok(draft) => {
                let q = draft.estimate;
                sh.send_draft = Some((
                    tui::SendConfirm {
                        request,
                        recipients: vec![(dest.to_string(), q.total)],
                        total: q.total,
                        inputs_sum: q.inputs_sum,
                        n_inputs: q.n_inputs,
                        fee: q.fee,
                        change: q.change,
                        priority,
                        sweep: true,
                        sweep_tx: sweep_tx.map(hex::encode),
                        sweep_below: below,
                        picked_inputs: 0,
                        source,
                    },
                    draft,
                ));
            }
            Err(e) => {
                let msg = format!("cannot price the sweep: {e}");
                sh.send_error = Some(msg.clone());
                sh.say(Severity::Err, msg);
            }
        }
    });
}

pub(super) fn send_broadcast(ctx: &Ctx, app: &mut App) {
    if app.send_confirm.is_none() {
        return;
    }
    if app.s_password.is_empty() {
        app.focus = Some(tui::Focus::SPassword);
        app.note(Severity::Err, "the wallet password is required");
        return;
    }
    let typed = app.s_password.clone();
    zeroize::Zeroize::zeroize(&mut *app.s_password);
    let (wallet_arc, identity, network) = {
        let sh = lock_shared(&ctx.shared);
        (sh.wallet.clone(), sh.wallet_identity.clone(), sh.network)
    };
    let Some(wallet_arc) = wallet_arc else {
        app.note(Severity::Err, "no wallet");
        return;
    };
    app.focus = None;
    let c = match app.send_confirm.take() {
        Some(c) => c,
        None => return,
    };
    // The reviewed build, if it is still here. Enter signs exactly what
    // the screen priced; without it (a review that predates the draft),
    // the send is built again at the confirmed priority.
    let prebuilt = app.send_prebuilt.take();
    let shared = ctx.shared.clone();
    let payments: Vec<(MoneroAddress, u64)> = c
        .recipients
        .iter()
        .filter_map(|(a, n)| MoneroAddress::from_str(network, a).ok().map(|p| (p, *n)))
        .collect();
    if payments.len() != c.recipients.len() {
        app.note(
            Severity::Err,
            "a recipient address could not be parsed — review the send again",
        );
        return;
    }
    // A sweep cannot be re-derived from the confirm screen: the amount
    // was solved from the inputs and a fresh build would produce a
    // different transaction with change. Sign the reviewed build or
    // send the user back to price it again.
    if c.sweep && prebuilt.is_none() {
        toast_err(
            ctx,
            "sweep quote expired — press enter on the form to price it again",
        );
        return;
    }
    app.note(Severity::Info, "verifying password + broadcasting…");
    ctx.rt.spawn(async move {
        let file = match identity {
            Some(id) => id.file,
            None => wallet_arc.lock().await.file.clone(),
        };
        let pw_ok = tokio::task::spawn_blocking(move || wallet::check_password_path(&file, &typed))
            .await
            .is_ok_and(|r| r.is_ok());
        if !pw_ok {
            let mut sh = lock_shared(&shared);
            if let Some(draft) = prebuilt {
                sh.send_draft = Some((c, draft));
            }
            sh.send_error = Some("wrong wallet password".to_string());
            sh.say(Severity::Err, "wrong wallet password");
            return;
        }
        let (wallet, daemon, tip) = {
            let sh = lock_shared(&shared);
            (sh.wallet.clone(), sh.daemon.clone(), sh.tip)
        };
        let (Some(wallet), Some(daemon)) = (wallet, daemon) else {
            send_failed(&shared, "no wallet/daemon");
            return;
        };
        if !Arc::ptr_eq(&wallet, &wallet_arc) {
            send_failed(&shared, "wallet changed — review the send again");
            return;
        }
        let mut w = wallet.lock().await;
        let sent = match prebuilt {
            Some(draft) => wallet::send_draft(&daemon, &mut w, draft, &payments).await,
            None => {
                build_and_send_from(
                    &daemon,
                    &mut w,
                    &payments,
                    tip,
                    c.priority.priority(),
                    c.source,
                )
                .await
            }
        };
        match sent {
            Ok(res) => {
                let _ = save(&w);
                // The confirmed quote and the paid fee are reported
                // separately on purpose: they should agree, and if a new
                // block moved the tip between the two they may not —
                // saying both is what makes that visible.
                let quoted = if res.fee == c.fee {
                    String::new()
                } else {
                    format!(" (quoted {})", wallet::format_xmr(c.fee))
                };
                shared.lock().unwrap_or_else(|e| e.into_inner()).say(
                    Severity::Ok,
                    format!(
                        "{} {} to {} · fee {}{} · {} inputs of {} · tx {}",
                        if c.sweep { "swept" } else { "sent" },
                        wallet::format_xmr(c.total),
                        match c.recipients.len() {
                            1 => c.recipients[0].0.clone(),
                            n => format!("{n} recipients"),
                        },
                        wallet::format_xmr(res.fee),
                        quoted,
                        res.n_inputs,
                        wallet::format_xmr(res.inputs_sum),
                        hex::encode(res.tx_hash)
                    ),
                );
                // The tick belongs to the broadcast, not to a later block:
                // this is the moment the money actually left.
                shared.lock().unwrap_or_else(|e| e.into_inner()).sent = true;
            }
            Err(e) => send_failed(&shared, format!("send failed: {e}")),
        }
    });
}
