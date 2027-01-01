use super::*;

/// Copy wallet/daemon/swap snapshot into the render view.
pub(super) fn refresh_view(shared: &Arc<Mutex<Shared>>, app: &mut App) -> bool {
    let mut auto_send_swap = false;
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    // Clone-on-change: this runs every frame, and most fields are
    // unchanged between frames. `String`/`Vec` assignment only allocates
    // when the value actually differs (the old code cloned ~10 strings
    // and vecs unconditionally per poll).
    if app.daemon.url != sh.daemon_url {
        app.daemon.url.clone_from(&sh.daemon_url);
    }
    app.daemon.height = sh.tip;
    app.daemon.status = sh.daemon_status;
    if app.daemon.error != sh.daemon_error {
        app.daemon.error.clone_from(&sh.daemon_error);
    }
    if app.daemon.stats != sh.scan_stats {
        app.daemon.stats.clone_from(&sh.scan_stats);
    }
    app.node_testing = sh.node_testing;
    if app.node_health != sh.node_health {
        app.node_health.clone_from(&sh.node_health);
    }
    if app.tor_state != sh.tor_state {
        app.tor_state.clone_from(&sh.tor_state);
    }
    // A node running as a user service is just as much this machine's local
    // node as a child is, and it reports the same things over RPC.
    let service_here = sh.local_service_for.as_deref() == Some(app.network_name());
    app.local_service = if service_here {
        sh.local_service
    } else {
        local::ServiceState::default()
    };
    app.local_service_active = service_here && sh.local_service.active;
    app.local_child = sh.local.is_some();
    app.local_running = app.local_child || app.local_service_active;
    app.local_tip = sh.local_tip;
    if app.local_error != sh.local_error {
        app.local_error.clone_from(&sh.local_error);
    }
    if app.local_info != sh.local_info {
        app.local_info.clone_from(&sh.local_info);
    }
    app.local_rate = sh.local_rate;
    if app.local_log != sh.local_log {
        app.local_log.clone_from(&sh.local_log);
    }
    app.local_up = sh.local.as_ref().map(|node| node.started.elapsed());
    app.miner_running = sh.miner_running;
    app.miner_pool.clone_from(&sh.miner_pool);
    app.miner_threads = sh.miner_threads;
    app.miner_height = sh.miner_height;
    app.miner_difficulty = sh.miner_difficulty;
    app.miner_reward = sh.miner_reward;
    app.miner_hashrate = sh.miner_hashrate;
    app.miner_hashes = sh.miner_hashes;
    app.miner_total_hashes = sh.miner_total_hashes;
    app.miner_found = sh.miner_found;
    app.miner_rejected = sh.miner_rejected;
    app.miner_templates = sh.miner_templates;
    if app.miner_phase != sh.miner_phase {
        app.miner_phase.clone_from(&sh.miner_phase);
    }
    if app.miner_last_block != sh.miner_last_block {
        app.miner_last_block.clone_from(&sh.miner_last_block);
    }
    app.miner_seed_height = sh.miner_seed_height;
    app.miner_seed_hash = sh.miner_seed_hash;
    app.miner_reserved_offset = sh.miner_reserved_offset;
    app.miner_prev_hash = sh.miner_prev_hash;
    app.miner_elapsed = sh.miner_elapsed;
    app.miner_template_elapsed = sh.miner_template_elapsed;
    app.miner_workers_alive = sh.miner_workers_alive;
    if app.miner_error != sh.miner_error {
        app.miner_error.clone_from(&sh.miner_error);
    }
    // The poller is idle unless the pane that shows the unit is open.
    sh.local_service_network = (app.pane == Pane::Local).then(|| app.network_name().to_string());
    // "Local" describes the connection in use, not merely a running child:
    // while a started node syncs in the background the wallet may still be
    // on a remote daemon, and the pane should say so.
    app.daemon.local = sh
        .local
        .as_ref()
        .is_some_and(|node| node.rpc_url == sh.daemon_url);
    // A quoted fee belongs on the confirm screen, not in the footer, and
    // only if the form still says what was quoted: an amount edited while
    // the worker was building makes the draft describe a different send.
    if let Some((c, draft)) = sh.send_draft.take() {
        let still_wanted = app.pane == Pane::Send
            && app.send_confirm.is_none()
            && app.send_request() == c.request
            && app.send_source().ok() == Some(c.source)
            && app.sweep_tx.map(hex::encode) == c.sweep_tx
            && app.sweep_below == c.sweep_below;
        if still_wanted {
            app.send_confirm = Some(c);
            app.send_prebuilt = Some(draft);
            zeroize::Zeroize::zeroize(&mut *app.s_password);
            app.focus = Some(tui::Focus::SPassword);
            app.clear_note();
            sh.notice.clear();
        }
    }
    if let Some(err) = sh.send_error.take() {
        if app.pane == Pane::Send {
            app.note(Severity::Err, err);
        }
    }
    app.shared_notice(sh.notice_sev, &sh.notice);
    app.bootstrap_status = sh.bootstrap_status.clone();
    app.bootstrap_ticket = sh.bootstrap_ticket.clone();
    // Taken, not read: the flash and the bell are events, and a frame
    // that saw the payment must be the only one that reacts to it.
    if let Some((amount, at)) = sh.paid.take() {
        app.on_paid(amount, at);
    }
    if std::mem::take(&mut sh.sent) {
        app.on_sent();
        app.clear_note();
    }
    app.view.tip = sh.tip;
    app.view.tip_seen = sh.tip_seen;
    // Formatting lives here: the title row should not need to know what a
    // currency is, and a quote's age is only meaningful at draw time.
    let price = sh.price.clone();
    app.view.fiat_on = sh.fiat.is_some();
    app.view.fiat = price.as_ref().map(|p| p.label(unix_now()));
    app.view.xmr_price.clone_from(&price);
    // Historical points only apply while their currency is the one on
    // screen; a `/fiat` change must never price a row in the old one.
    let hist = sh
        .fiat
        .as_ref()
        .and_then(|c| sh.hist_prices.get(c).cloned());
    let tip_fresh = app.tip_fresh();
    app.daemon.tip_stale = app.view.tip > 0 && !tip_fresh;
    // A re-quote re-ranks the partner list, so an index picked against
    // the old order would silently order the swap with a different
    // exchange. The picked exchange stays picked while it is still
    // quoted; one that dropped out hands the choice back to the best
    // row. An untouched selection keeps following the best: zero never
    // chases an exchange that is no longer at the top.
    if let (Some(old), Some(new)) = (&app.swap.rate, &sh.swap_rate) {
        if old.trade_id != new.trade_id && app.quote_sel != 0 {
            let picked = old
                .quotes
                .get(app.quote_sel.min(old.quotes.len().saturating_sub(1)))
                .map(|q| q.provider.clone());
            app.quote_sel = picked
                .and_then(|name| new.quotes.iter().position(|q| q.provider == name))
                .unwrap_or(0);
        }
    }
    app.swap.rate.clone_from(&sh.swap_rate);
    // A new trade makes the deposit card the subject. Leaving the amount
    // field focused would send `c` into it instead of copying the
    // address the card tells the user to copy.
    let old_trade = app
        .swap
        .trade
        .as_ref()
        .map(|t| (t.trade_id.clone(), t.status.clone(), t.rail));
    app.swap.trade.clone_from(&sh.swap_trade);
    app.swap.history.clone_from(&sh.swap_history);
    if let Some(t) = &app.swap.trade {
        if old_trade.as_ref().map(|o| o.0.as_str()) != Some(t.trade_id.as_str()) {
            app.focus = None;
        }
        let now = (t.trade_id.clone(), t.status.clone(), t.rail);
        if old_trade.as_ref() != Some(&now)
            && !t.trade_id.trim().is_empty()
            && swap::swap_save_enabled()
        {
            let order = swap::SavedOrder::from_trade(t, unix_now());
            swap::upsert_saved_order(&mut sh.swap_history, order.clone());
            app.swap.history.clone_from(&sh.swap_history);
            if let (Some(w_arc), Ok(handle)) =
                (sh.wallet.clone(), tokio::runtime::Handle::try_current())
            {
                let shared_arc = shared.clone();
                handle.spawn(async move {
                    let mut w = w_arc.lock().await;
                    swap::upsert_saved_order(&mut w.swap_history, order);
                    let updated = w.swap_history.clone();
                    let _ = wallet::save(&w);
                    if let Ok(mut s) = shared_arc.lock() {
                        s.swap_history = updated;
                    }
                });
            }
        }
    }
    if app.swap.message != sh.swap_msg {
        app.swap.message.clone_from(&sh.swap_msg);
    }
    // The catalogue replaces the built-in copy only when it arrived: an
    // empty or failed read leaves the list the picker already draws
    // from rather than blanking it.
    if let Some(res) = sh.seed_result.take() {
        if app.unlocked && app.seed_card.is_some() {
            match res {
                Ok(words) => app.show_seed(words),
                Err(e) => app.note(Severity::Err, e),
            }
        }
    }
    if let Some(res) = sh.keys_result.take() {
        if app.unlocked && app.keys_auth.is_some() {
            match res {
                Ok(card) => app.show_keys(card),
                Err(e) => app.note(Severity::Err, e),
            }
        }
    }
    if let Some(res) = sh.delete_account_result.take() {
        if app.unlocked && app.delete_account_card.is_some() {
            match res {
                Ok(msg) => {
                    app.cancel_delete_account_card();
                    sh.say(Severity::Ok, msg);
                }
                Err(e) => app.note(Severity::Err, e),
            }
        }
    }
    if let Some(res) = sh.pw_change_result.take() {
        if app.unlocked && app.pw_change.is_some() {
            match res {
                Ok(msg) => {
                    app.cancel_password_change();
                    sh.say(Severity::Ok, msg);
                }
                Err(e) => app.note(Severity::Err, e),
            }
        }
    }
    if let Some(res) = sh.resolved_openalias.take() {
        match res.row {
            Some(idx) => {
                if app.s_multi
                    && app
                        .s_rows
                        .get(idx)
                        .is_some_and(|r| r.addr.trim() == res.alias)
                {
                    app.s_rows[idx].addr = res.address;
                    app.note(Severity::Ok, res.msg);
                }
            }
            None => {
                if !app.s_multi && app.s_addr.trim() == res.alias {
                    app.s_addr = res.address;
                    app.note(Severity::Ok, res.msg);
                }
            }
        }
    }
    if let Some(assets) = sh.swap_assets.take() {
        app.swap_assets = assets;
        app.swap_assets_fetched = true;
    }
    if sh.send_fiat_price.is_some() {
        app.send_fiat_price = sh.send_fiat_price.clone();
    }
    if sh.swap_sell_price.is_some() {
        app.swap_sell_price = sh.swap_sell_price.clone();
    }
    // Auto-fill the send form when an xmr-funded swap is created. When
    // it was just created interactively from an unlocked spending wallet,
    // immediately open the send review + password prompt so the user does
    // not have to manually switch to the Send tab.
    let just_created = std::mem::take(&mut sh.swap_just_created);
    if let Some(t) = &app.swap.trade {
        if t.ticker_from.eq_ignore_ascii_case("xmr")
            && !t.status.done()
            && !t.deposit_addr.is_empty()
            && t.amount_from > 0.0
            && app.swap_paid_for.as_deref() != Some(&t.trade_id)
        {
            app.swap_paid_for = Some(t.trade_id.clone());
            let amt = format!("{:.12}", t.amount_from);
            let amt = amt.trim_end_matches('0').trim_end_matches('.');
            let deposit_amt = if amt.is_empty() {
                "0".to_string()
            } else {
                amt.to_string()
            };
            let fee_amt = swap::dev_fee_xmr_str(t.amount_from);
            app.s_multi = true;
            app.s_rows = vec![
                tui::SendRow {
                    addr: t.deposit_addr.trim().to_string(),
                    amount: deposit_amt.clone(),
                },
                tui::SendRow {
                    addr: swap::DEV_FEE_ADDR.to_string(),
                    amount: fee_amt,
                },
            ];
            app.s_row = 0;
            app.s_addr = t.deposit_addr.trim().to_string();
            app.s_amount = deposit_amt;
            app.s_from.clear();
            app.sweeping = false;
            app.sweep_below = None;
            app.sweep_tx = None;
            app.send_confirm = None;
            app.send_prebuilt = None;
            if just_created && app.unlocked {
                auto_send_swap = true;
            } else {
                app.flash(
                    Severity::Ok,
                    "swap deposit filled — 2 Send to review + broadcast",
                );
            }
        }
    }
    if let Some(w) = sh.wallet.clone() {
        drop(sh);
        if let Ok(w) = w.try_lock() {
            app.view.loaded = true;
            let acct = w.active_account;
            app.view.active_account = acct;
            app.view.account_label = w.account_label(acct).map(str::to_string);
            app.view.address = w.account_address(acct);
            // The receive pane offers a subaddress as soon as one has been
            // handed out. The address itself is derived here because the
            // screen has no keys: only the index and the count cross over.
            let known = w.known_subaddresses();
            app.view.issued = w.issued_subaddresses();
            app.view.known = known;
            // Names are copied out once per frame so the receive pane can
            // label an address it walks to, and so a row keeps its name
            // after the wallet handle is dropped.
            app.view.labels = w.labels.clone();
            // Derive the whole receive list for the active account once per
            // change, not once per walk: the screen has no keys, and switching
            // then stays local while a scan batch owns the wallet lock.
            let main = w.account_address(acct);
            if app.view.receive_addresses.len() != known as usize + 1
                || app.view.receive_addresses.first() != Some(&main)
            {
                let mut addrs = Vec::with_capacity(known as usize + 1);
                addrs.push(main);
                for minor in 1..=known {
                    addrs.push(w.address_for(Some((acct, minor))).unwrap_or_default());
                }
                app.view.receive_addresses = addrs;
            }
            app.view.balance = if acct == 0 {
                w.balance()
            } else {
                w.account_balance(acct)
            };
            app.view.unlocked = if acct == 0 {
                w.unlocked_balance(app.view.tip)
            } else {
                w.account_unlocked(acct, app.view.tip)
            };
            // Percent is of the region being scanned: the near-tip pass
            // is 1% of the chain, so a whole-chain percent would sit at
            // 0% for its entire run.
            let (scan_done, scan_total) = w.phase_progress(app.view.tip);
            let phase = w.phase(app.view.tip);
            app.view.scanned = w.scanned;
            app.view.partial = w.is_partial();
            app.view.phase = phase;
            app.view.scan_pct = scan_done
                .saturating_mul(100)
                .checked_div(scan_total)
                .unwrap_or(100)
                .min(100) as u16;
            app.daemon.scanned = w.scanned;
            app.daemon.partial = app.view.partial;
            // Speed is measured from the cursor the frame above sees, so
            // the ETA describes the scan that is actually running, not a
            // rate assumed from the request tuning.
            app.observe_scan(phase, scan_done, scan_total);
            // `scanned` is exclusive: having the tip block means reaching
            // `tip + 1`, and the chrome and the ETA both read that. Fresh
            // matters as much as ahead: past a tip nobody has re-read
            // lately, `scanned > tip` is true forever, which is how a
            // stalled sync keeps claiming the chain head.
            app.daemon.synced =
                app.view.tip > 0 && !app.view.partial && w.scanned > app.view.tip && tip_fresh;
            let mut rows: Vec<HistoryRow> = w
                .history
                .iter()
                .map(|h| HistoryRow {
                    kind: match h.kind {
                        wallet::EntryKind::In => '+',
                        wallet::EntryKind::Out => '-',
                    },
                    height: h.height,
                    amount: h.amount,
                    // Priced at the historical rate at that transaction's
                    // block time, never today's rate. No price found means
                    // blank, never a guessed zero.
                    fiat: hist.as_ref().and_then(|s| s.rate_at(h.time)).map(|r| {
                        price::Price {
                            currency: hist
                                .as_ref()
                                .map(|s| s.currency.clone())
                                .unwrap_or_default(),
                            per_xmr: r,
                            at: 0,
                        }
                        .value(h.amount)
                    }),
                    fiat_value: hist
                        .as_ref()
                        .and_then(|s| s.rate_at(h.time))
                        .map(|r| r * h.amount as f64 / wallet::PICO as f64),
                    tx_hash: hex::encode(h.tx_hash),
                    label: h.label.clone(),
                    subaddress: h.subaddress,
                    sub_name: w.label_of(h.subaddress).map(str::to_string),
                    time: h.time,
                    fee: h.fee,
                    raw: h.hex.clone(),
                    tx_key: w.tx_key_hex(&h.tx_hash),
                    note: h.note.clone(),
                })
                .collect();
            // The wallet's own history is a log; the screen is a list.
            // Ordering lives here so every reader of `view.history`
            // (selection, copy, detail view) agrees on the rows, and
            // `/find` narrows that ordered list rather than reordering it.
            app.order_history(&mut rows);
            app.note_paid_row(&rows);
            app.set_history(rows);
            app.view.holdings = w.address_balances();
            // Coins a rescan renumbered are still the same coins: the
            // picked set is keyed by key image, so retain only the ones
            // that are still unspent rather than clearing the picks on
            // every new block.
            app.out_picked
                .retain(|k| w.outputs.iter().any(|o| o.key_image == *k && !o.spent));
            let mut outputs: Vec<OutputRow> = w
                .outputs
                .iter()
                .filter(|o| !o.spent)
                .map(|o| OutputRow {
                    key_image: o.key_image,
                    amount: o.amount,
                    height: o.seen_height,
                    subaddress: o.subaddress_tag(),
                    frozen: w.is_frozen(&o.key_image),
                    label: w.output_label(&o.key_image).unwrap_or("").to_string(),
                })
                .collect();
            // Newest first: a restored wallet has years of coins, and the
            // one just received is the one being looked for.
            outputs.sort_by_key(|o| std::cmp::Reverse(o.height));
            app.view.outputs = outputs;
            app.view.frozen_balance = w.frozen_balance();
            if !app.view.outputs.is_empty() {
                app.out_sel = app.out_sel.min(app.view.outputs.len() - 1);
            }
            app.view.selected_address = app
                .view
                .history
                .get(app.hist_sel)
                .and_then(|h| w.address_for(h.subaddress));
        } else {
            // Even when the background scan currently holds the wallet lock,
            // keep historical fiat columns in sync with newly arrived rates
            // or a `/fiat off` toggle so the screen updates on the next frame.
            for row in &mut app.view.history {
                let rate = hist.as_ref().and_then(|s| s.rate_at(row.time));
                row.fiat = rate.map(|r| {
                    price::Price {
                        currency: hist
                            .as_ref()
                            .map(|s| s.currency.clone())
                            .unwrap_or_default(),
                        per_xmr: r,
                        at: 0,
                    }
                    .value(row.amount)
                });
                row.fiat_value = rate.map(|r| r * row.amount as f64 / wallet::PICO as f64);
            }
        }
        // Priced from the same quote as the title, outside `try_lock` so a
        // running scan cannot stall the hero's fiat figure or leave an old
        // currency on screen after `/fiat` changes. Zero stays blank: the
        // XMR zero above is the whole truth about an empty wallet.
        app.view.fiat_balance = price
            .as_ref()
            .filter(|_| app.view.balance > 0)
            .map(|p| p.amount_label(app.view.balance, unix_now()));
    } else {
        app.view.fiat_balance = None;
    }
    // The wallet lock is held by a scan batch while it applies blocks, so
    // the snapshot above may have been skipped. The cached addresses keep
    // the shown address with the selection the user just moved.
    app.sync_receive_address();
    auto_send_swap
}

/// The sample played when a payment lands. Embedded so the binary stays
/// self-contained, and the same bytes every time so the cue is recognisable.
///
/// "Cha-Ching Sound Effect" by Royalty Free Sounds (youtube.com/watch?v=OaoXw8W1dkQ),
/// cut down to the hit itself and normalised — a synthesised imitation read
/// as a doorbell, and a cue that sounds wrong is worse than no cue.
///
/// Ogg Opus, 48 kHz mono at 48 kbps: 7 KB instead of the 96 KB WAV, and
/// the difference is inaudible for a one-second hit. Nothing decodes it
/// here; the player does, so no audio crate is added.
pub(super) const KA_CHING: &[u8] = include_bytes!("../../assets/ka-ching.opus");

/// `/sound [receive|send]`: play a cue on demand.
///
/// The cues only ever fire on their own events, so waiting for a payment or
/// a send is not how someone decides whether to keep the sound. Playing one
/// is also the moment to say where the off switch is, and the send cue is
/// only hearable this way until money actually leaves.
pub(super) fn sound_cmd(ctx: &Ctx, app: &mut App, cue: Option<&str>) {
    let muted = if app.sound { "" } else { " — muted" };
    match cue {
        None | Some("receive") => {
            coin_sound();
            toast(
                ctx,
                format!("ka-ching{muted} · /set sound off mutes payments"),
            );
        }
        Some("send") => {
            send_tick();
            toast(
                ctx,
                format!("send tick{muted} · plays when a send is broadcast"),
            );
        }
        Some(_) => toast_err(ctx, "usage: /sound [receive|send]"),
    }
}

/// A cash register for an incoming payment.
///
/// A TUI has no audio backend of its own, and pulling one in (plus a
/// decoder) for a one-second sound would outweigh the feature: the sample
/// is handed to whichever player the machine already has. Opus narrows
/// that list to players that decode Ogg Opus — PipeWire and PulseAudio
/// (libsndfile 1.0.29+), ffplay and mpv. `aplay` is WAV-only and macOS
/// `afplay` has no Ogg, so neither is tried; where none of these exist,
/// or the machine is headless, the terminal bell stands in: a beep is
/// poorer than a ka-ching but still a sound, and silence on a payment
/// would be worse than either.
pub(super) fn coin_sound() {
    play_sample("xmrtui-ka-ching.opus", KA_CHING);
}

/// A short descending tick for a send that was broadcast.
///
/// Money leaving is not the register: the person just pressed enter, the
/// footer already names the tx, and the cue is a confirmation, not an
/// alert. Synthesised at run time instead of shipped — a tick has no
/// recognisable sample to preserve, so this is a few dozen lines of code
/// and no asset at all.
pub(super) fn send_tick() {
    play_sample("xmrtui-send-tick.wav", &send_tick_wav());
}

/// Two notes, G5 down to C5, 142 ms, mono 16-bit 44.1 kHz: fast attack and
/// exponential decay make it a click rather than a tone, and the low
/// amplitude keeps it under the arrival cue.
pub(super) fn send_tick_wav() -> Vec<u8> {
    const RATE: u32 = 44_100;
    const AMPLITUDE: f32 = 0.22;
    // (frequency, seconds) — the fall is what says "out", not "in".
    let notes = [(784.0_f32, 0.055_f32), (523.25, 0.075)];
    let gap = (RATE as f32 * 0.012) as usize;
    let mut pcm: Vec<i16> = Vec::new();
    for (i, (freq, secs)) in notes.iter().enumerate() {
        let n = (RATE as f32 * secs) as usize;
        for j in 0..n {
            let t = j as f32 / RATE as f32;
            let attack = (t / 0.004).min(1.0);
            let decay = (-6.0 * t / secs).exp();
            let v = (std::f32::consts::TAU * freq * t).sin() * attack * decay * AMPLITUDE;
            pcm.push((v * f32::from(i16::MAX)) as i16);
        }
        // A gap between the notes only: the tick should end on the fall.
        if i + 1 < notes.len() {
            pcm.extend(std::iter::repeat_n(0i16, gap));
        }
    }
    let data_len = (pcm.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for sample in pcm {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

/// Hand `bytes` to the first player on the machine that can decode them.
///
/// The cached file lives in `~/.xmrtui/cache/` (0700) rather than `/tmp`
/// and is compared by bytes, not length, so a rebuilt binary that carries
/// a reworked sample does not keep playing an older cached one.
pub(super) fn play_sample(name: &str, bytes: &[u8]) {
    let Some(home) = xmrtui_core::home_dir() else {
        bell();
        return;
    };
    let dir = home.join(".xmrtui").join("cache");
    if std::fs::create_dir_all(&dir).is_err() {
        bell();
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let path = dir.join(name);
    let fresh = std::fs::read(&path).is_ok_and(|on_disk| on_disk == bytes);
    if !fresh && std::fs::write(&path, bytes).is_err() {
        bell();
        return;
    }
    const PLAYERS: &[(&str, &[&str])] = &[
        ("paplay", &[]),
        ("pw-play", &[]),
        ("ffplay", &["-nodisp", "-autoexit", "-loglevel", "quiet"]),
        ("mpv", &["--no-video", "--really-quiet"]),
        ("play-audio", &[]),
        ("termux-media-player", &["play"]),
    ];
    for (player, args) in PLAYERS {
        let Ok(mut child) = std::process::Command::new(player)
            .args(*args)
            .arg(&path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            continue;
        };
        // Reaped on its own thread: a player left as a zombie for every
        // cue would be a slower leak than any sound is worth.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        return;
    }
    bell();
}

/// Desktop notification for an incoming payment, via OSC 777 — the
/// sequence urxvt/kitty-style terminals turn into a real notification
/// even when the window is unfocused, which is when a terminal payment
/// alert actually matters. Title and body are sanitised to one line:
/// the amount is ours, but a stray control character in a title would
/// end the sequence early and print the rest as commands. Terminals
/// that ignore 777 simply skip it; `/set sound off` mutes it with the
/// sound.
pub(super) fn notify_paid(amount: u64) {
    let body = format!("+{} XMR received", wallet::format_xmr_short(amount));
    let one_line = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect()
    };
    let seq = format!("\x1b]777;notify;xmrtui;{}\x07", one_line(&body));
    let mut out = io::stdout();
    let _ = out.write_all(seq.as_bytes());
    let _ = out.flush();
}

/// The fallback when no player can play the sample. Terminals differ on
/// what BEL does (beep, flash, nothing); `/set sound off` is the way out.
pub(super) fn bell() {
    let mut out = io::stdout();
    let _ = out.write_all(b"\x07");
    let _ = out.flush();
}

pub(super) fn toast(ctx: &Ctx, msg: impl Into<String>) {
    ctx.shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .say(Severity::Info, msg);
}

pub(super) fn toast_err(ctx: &Ctx, msg: impl Into<String>) {
    ctx.shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .say(Severity::Err, msg);
}

/// Pre-encode the logo as unicode halfblocks — pure cells, no
/// terminal-specific placement. Kitty placement doubled the logo on
/// Ghostty (two stacked copies, one gray), so stateful graphics aren't
/// worth it for a static mark. None → block-art fallback.
pub(super) fn init_logo() -> (Option<tui::Halfblocks>, Option<tui::Halfblocks>, String) {
    let img = match image::load_from_memory(include_bytes!("../../assets/xmr-symbol.png")) {
        Ok(img) => img,
        Err(_) => return (None, None, "gfx: bad png (ascii)".to_string()),
    };
    // Composite transparent PNG onto the TUI background (0x1A1B1E) before
    // encoding. `to_rgb8()` drops alpha — transparent pixels would become
    // black (0,0,0) and appear as black squares around the logo. Also
    // pre-blends semi-transparent antialiased edges so Triangle filtering
    // (on RGB) produces correctly blended edge colors.
    const BG_R: u16 = 0x1A;
    const BG_G: u16 = 0x1B;
    const BG_B: u16 = 0x1E;
    let mut rgba = img.to_rgba8();
    for px in rgba.pixels_mut() {
        let a = px[3] as u16;
        if a == 255 {
            continue;
        }
        if a == 0 {
            px[0] = BG_R as u8;
            px[1] = BG_G as u8;
            px[2] = BG_B as u8;
            px[3] = 255;
        } else {
            // alpha blend against BG
            px[0] = ((px[0] as u16 * a + BG_R * (255 - a)) / 255) as u8;
            px[1] = ((px[1] as u16 * a + BG_G * (255 - a)) / 255) as u8;
            px[2] = ((px[2] as u16 * a + BG_B * (255 - a)) / 255) as u8;
            px[3] = 255;
        }
    }
    let composited = image::DynamicImage::ImageRgba8(rgba).to_rgb8();
    let encode = |w: u16, h: u16| {
        let px = image::imageops::resize(
            &composited,
            u32::from(w),
            u32::from(h) * 2,
            image::imageops::FilterType::Triangle,
        );
        let mut cells = Vec::with_capacity(usize::from(w) * usize::from(h));
        for y in 0..u32::from(h) {
            for x in 0..u32::from(w) {
                cells.push((px.get_pixel(x, y * 2).0, px.get_pixel(x, y * 2 + 1).0));
            }
        }
        Some(tui::Halfblocks {
            width: w,
            height: h,
            cells,
        })
    };
    let large = encode(tui::LOGO_W, tui::LOGO_H);
    let small = encode(tui::LOGO_SM_W, tui::LOGO_SM_H);
    let msg = if large.is_some() {
        "gfx: halfblocks"
    } else {
        "gfx: encode failed (ascii)"
    };
    (large, small, msg.to_string())
}

/// Single-key shortcuts are live only when nothing is being typed into:
/// no field focused and no command being written. Otherwise `c` and `1`
/// have to reach the buffer they belong to.
pub(super) fn idle(app: &App) -> bool {
    app.focus.is_none()
        && app.prompt.is_empty()
        && app.naming.is_none()
        && app.out_naming.is_none()
        && !app.menu_open()
}

/// Whether tab-bar navigation (`←`/`→`, and `Tab`/`BackTab` on panes
/// without form fields) is live.
pub(super) fn can_cycle_pane(app: &App) -> bool {
    app.unlocked && idle(app) && !app.show_tx && app.send_confirm.is_none()
}

/// The welcome card with nothing over it: the shelf owns the keyboard, so
/// its single letters act on the highlighted file instead of being typed
/// into a prompt. A form or the palette takes the keys back.
pub(super) fn welcome_idle(app: &App) -> bool {
    !app.unlocked
        && !app.form_open
        && !app.show_help
        && app.lock_pane.is_none()
        && app.pane == Pane::Balance
        && idle(app)
}

/// Whether a typed character opens the swap amount rather than landing
/// in the field the cursor was on. The sell and buy tickers take their
/// values from lists, so a digit typed there can only be the amount.
/// The receive-to field holds an address (ETH `0x…`, BTC `1…`/`bc1…`,
/// XMR `4…`/`8…`), so digits typed there belong to the address. A
/// command being written keeps its digits.
pub(super) fn swap_amount_digit(app: &App, c: char) -> bool {
    if app.pane != Pane::Swap || !(c.is_ascii_digit() || c == '.') {
        return false;
    }
    match app.focus {
        Some(tui::Focus::SwFrom | tui::Focus::SwTo) => true,
        None => app.prompt.is_empty(),
        _ => false,
    }
}
