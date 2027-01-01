use super::*;

pub(super) fn cyphergoat_client() -> swap::CypherGoat {
    // One place decides relay versus direct, so the quote, the create and
    // the status call can never reach different services.
    swap::CypherGoat::from_env()
}

/// Read the asset catalogue once per run. The list already on screen is
/// the built-in one, so a failed read costs only the freshest chains — but
/// it is said out loud rather than left to look like a fresh list.
pub(super) fn swap_load_assets(ctx: &Ctx, app: &mut App) {
    if app.swap_assets_fetched {
        return;
    }
    app.swap_assets_fetched = true;
    let shared = ctx.shared.clone();
    let t = cyphergoat_client();
    ctx.rt.spawn(async move {
        match t.assets().await {
            Ok(list) => shared.lock().unwrap_or_else(|e| e.into_inner()).swap_assets = Some(list),
            // Trading still works on the built-in list, so this is a note
            // rather than a failure: say why the newest chains did not
            // arrive instead of pretending the list is current.
            Err(e) => shared.lock().unwrap_or_else(|e| e.into_inner()).say(
                Severity::Info,
                format!("asset list: {e} — using the built-in list"),
            ),
        }
    });
}

/// Enter in the asset list: the highlighted ticker and chain go into the
/// field it was opened from, and the cursor lands back there.
pub(super) fn asset_enter(ctx: &Ctx, app: &mut App) {
    match app.take_asset_picker() {
        Some((side, asset)) => {
            app.focus = Some(match side {
                tui::SwapSide::Sell => tui::Focus::SwFrom,
                tui::SwapSide::Buy => tui::Focus::SwTo,
            });
            toast(
                ctx,
                format!(
                    "{} on {}",
                    asset.ticker.to_uppercase(),
                    tui::network_name(&asset.network)
                ),
            );
        }
        None => toast_err(ctx, "nothing matches — esc clears the search"),
    }
}

/// Enter in the receive-to list. The new-subaddress row hands one out and
/// leaves it selected, which is the same thing `n` does from this pane.
pub(super) fn payout_enter(ctx: &Ctx, app: &mut App) {
    match app.take_payout_picker() {
        Some(tui::PayoutChoice::Address(index)) => {
            app.receive_index = Some(index.unwrap_or(0));
            // A typed address is a different choice, so walking to one of
            // ours replaces it rather than editing it.
            app.swap.payout_addr.clear();
            app.focus = Some(tui::Focus::SwPayout);
        }
        Some(tui::PayoutChoice::New) => issue_subaddress(ctx, app, true),
        None => {}
    }
}

/// A trade that is still moving money. A finished, expired or refunded
/// trade keeps its card but no longer blocks a fresh quote.
pub(super) fn swap_trade_live(app: &App) -> bool {
    app.swap.trade.as_ref().is_some_and(|t| !t.status.done())
}

/// An amount for a message: up to four decimals, no trailing zeros —
/// `0.01886` reads as `0.0189`, and `1` never as `1.0000`.
pub(super) fn trim_num(v: f64) -> String {
    format!("{v:.4}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

/// Whether the quote on screen was made for the form as it stands now.
/// Pair and chain edits already drop the rate; the amount is the one
/// field a user can change while the estimate stays up, and creating a
/// swap from the old number would order a different trade.
/// On-demand price lookups (typing a fiat amount in a form) can fail when
/// the API is rate-limiting; wait before asking for the same currency
/// again instead of spawning a request every frame.
pub(super) const ON_DEMAND_PRICE_BACKOFF: Duration = Duration::from_secs(60);

pub(super) fn ensure_send_fiat_price(ctx: &Ctx, app: &App) {
    let text = if let Some(card) = app.request_card.as_ref() {
        card.amount.as_str()
    } else if let Some(card) = app.donate_card.as_ref() {
        card.amount.as_str()
    } else if app.pane == Pane::Send {
        if app.s_multi {
            app.s_rows
                .get(app.s_row)
                .map(|row| row.amount.as_str())
                .unwrap_or("")
        } else {
            app.s_amount.as_str()
        }
    } else {
        return;
    };
    let Some(ccy) = price::detect_currency(text) else {
        return;
    };
    if app
        .view
        .xmr_price
        .as_ref()
        .is_some_and(|p| p.currency.eq_ignore_ascii_case(ccy))
        || app
            .send_fiat_price
            .as_ref()
            .is_some_and(|p| p.currency.eq_ignore_ascii_case(ccy))
    {
        return;
    }
    let currency = ccy.to_string();
    {
        let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        if sh.send_fiat_fetching.as_deref() == Some(currency.as_str()) {
            return;
        }
        if sh
            .send_fiat_failed
            .as_ref()
            .is_some_and(|(c, at)| c == &currency && at.elapsed() < ON_DEMAND_PRICE_BACKOFF)
        {
            return;
        }
        sh.send_fiat_fetching = Some(currency.clone());
    }
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        if let Ok(p) = price::quote("xmr", &currency).await {
            price::remember_quote(&p);
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.send_fiat_price = Some(p);
            sh.send_fiat_fetching = None;
            sh.send_fiat_failed = None;
        } else {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.send_fiat_fetching = None;
            sh.send_fiat_failed = Some((currency, Instant::now()));
        }
    });
}

pub(super) fn ensure_swap_sell_price(ctx: &Ctx, app: &App) {
    if app.pane != Pane::Swap {
        return;
    }
    let ticker = app.swap.from.trim().to_ascii_lowercase();
    if ticker.is_empty() || price::coingecko_id(&ticker).is_none() {
        return;
    }
    let currency = price::detect_currency(&app.swap.amount)
        .map(str::to_string)
        .or_else(|| app.view.xmr_price.as_ref().map(|p| p.currency.clone()))
        .unwrap_or_else(|| "usd".to_string());
    // When selling XMR in the same currency as the main XMR quote, reuse it.
    if ticker == "xmr"
        && app
            .view
            .xmr_price
            .as_ref()
            .is_some_and(|p| p.currency.eq_ignore_ascii_case(&currency))
    {
        return;
    }
    let already_cached = app
        .swap_sell_price
        .as_ref()
        .is_some_and(|(t, p)| t == &ticker && p.currency.eq_ignore_ascii_case(&currency));
    if already_cached {
        return;
    }
    let key = (ticker.clone(), currency.clone());
    {
        let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        if sh.swap_sell_price_fetching.as_ref() == Some(&key) {
            return;
        }
        if sh
            .swap_sell_price_failed
            .as_ref()
            .is_some_and(|(t, c, at)| {
                t == &key.0 && c == &key.1 && at.elapsed() < ON_DEMAND_PRICE_BACKOFF
            })
        {
            return;
        }
        sh.swap_sell_price_fetching = Some(key.clone());
    }
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        if let Ok(p) = price::quote(&ticker, &currency).await {
            if ticker == "xmr" {
                price::remember_quote(&p);
            }
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.swap_sell_price = Some((ticker, p));
            sh.swap_sell_price_fetching = None;
            sh.swap_sell_price_failed = None;
        } else {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.swap_sell_price_fetching = None;
            sh.swap_sell_price_failed = Some((key.0, key.1, Instant::now()));
        }
    });
}

pub(super) fn swap_quote_matches(app: &App) -> bool {
    let Some(rate) = app.swap.rate.as_ref() else {
        return false;
    };
    let amount = tui::App::parse_swap_amount_for(
        &app.swap.amount,
        &app.swap.from,
        app.swap_sell_price.as_ref(),
        app.view.xmr_price.as_ref(),
    )
    .unwrap_or(0.0);
    let expected = amount;
    if expected <= 0.0 || rate.amount_from <= 0.0 {
        return false;
    }
    // Fiat inputs (e.g. "100 USD") re-convert against the live price tick,
    // and some rails round deposit amounts to 6–8 decimals. Allow a small
    // tolerance so a background price tick or decimal rounding doesn't
    // force an endless re-quote loop when pressing Enter to create.
    let tol = if price::Price::looks_fiat(app.swap.amount.trim()) {
        (expected * 0.01).max(1e-6)
    } else {
        1e-6
    };
    (expected - rate.amount_from).abs() <= tol
}

/// Enter on the swap pane. A live trade refreshes; a finished one asks
/// for a fresh quote instead of creating a second order from the stale
/// estimate; an edited amount re-quotes before anything is created.
pub(super) fn swap_enter(ctx: &Ctx, app: &mut App) {
    if swap_trade_live(app) {
        swap_refresh(ctx);
    } else if app.swap.trade.is_some() {
        swap_quote(ctx, app);
    } else if app.swap.rate.is_some() && swap_quote_matches(app) {
        swap_create(ctx, app);
    } else {
        swap_quote(ctx, app);
    }
}

pub(super) fn set_swap_msg(ctx: &Ctx, app: &mut App, msg: String) {
    if let Ok(mut sh) = ctx.shared.lock() {
        sh.swap_msg.clone_from(&msg);
    }
    app.swap.message = msg;
}

pub(super) fn swap_quote(ctx: &Ctx, app: &mut App) {
    let rail = app.swap.rail;
    let router = swap::SwapRouter::new(cyphergoat_client(), swap::GhostSwap::from_env());
    if let Err(no_key) = router.require_ready(rail) {
        set_swap_msg(ctx, app, no_key);
        return;
    }
    let from = app.swap.from.to_lowercase();
    let to = app.swap.to.to_lowercase();
    // The chain the pair was picked on, not the ticker's usual one: usdt
    // on tron and usdt on eth are different swaps at different rates.
    let (from_net, to_net) = (
        app.swap.net_of(true, &app.swap_assets),
        app.swap.net_of(false, &app.swap_assets),
    );
    // Fiat amounts convert through the same helper the form previews
    // with, so what the field showed is what gets quoted. If the sell coin's
    // fiat price is still being fetched, resolve it inside the async task.
    let raw_amount = app.swap.amount.clone();
    let fiat_currency = price::detect_currency(&raw_amount)
        .map(str::to_string)
        .or_else(|| app.view.xmr_price.as_ref().map(|p| p.currency.clone()))
        .unwrap_or_else(|| "usd".to_string());
    let parsed_amount = tui::App::parse_swap_amount_for(
        &raw_amount,
        &from,
        app.swap_sell_price.as_ref(),
        app.view.xmr_price.as_ref(),
    );
    let resolved_amount = match parsed_amount {
        Ok(a) if a > 0.0 => Some(a),
        Ok(_) => {
            set_swap_msg(ctx, app, "enter an amount first".to_string());
            return;
        }
        Err(_) if price::Price::looks_fiat(&raw_amount) && price::coingecko_id(&from).is_some() => {
            None
        }
        Err(e) => {
            set_swap_msg(ctx, app, e);
            return;
        }
    };
    if from == to {
        set_swap_msg(ctx, app, "pick two different tickers".to_string());
        return;
    }
    let rate_mode = app.swap.rate_mode;
    let shared = ctx.shared.clone();
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.swap_msg = "quoting…".to_string();
    }
    ctx.rt.spawn(async move {
        let amount = match resolved_amount {
            Some(a) => a,
            None => match price::quote(&from, &fiat_currency).await {
                Ok(p) => {
                    if from == "xmr" {
                        price::remember_quote(&p);
                    }
                    let converted = p.parse_coin_amount(&raw_amount);
                    shared
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .swap_sell_price = Some((from.clone(), p));
                    match converted {
                        Ok(a) if a > 0.0 => a,
                        Ok(_) => {
                            shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg =
                                "enter an amount first".to_string();
                            return;
                        }
                        Err(e) => {
                            shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg = e;
                            return;
                        }
                    }
                }
                Err(e) => {
                    shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg = e;
                    return;
                }
            },
        };
        let quote_amount = amount;
        // Ask about Tor first: a stopped proxy is the usual reason a quote
        // never starts, and a local connect says so in milliseconds
        // instead of a request timeout.
        let msg = match router
            .quote(
                rail,
                &from,
                &to,
                &from_net,
                &to_net,
                quote_amount,
                rate_mode,
            )
            .await
        {
            Ok(rate) => {
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.swap_rate = Some(rate);
                sh.swap_trade = None;
                sh.swap_msg.clear();
                return;
            }
            Err(e) => e,
        };
        shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg = msg;
    });
}

pub(super) fn swap_create(ctx: &Ctx, app: &mut App) {
    let rate = match app.swap.rate.clone() {
        Some(r) => r,
        None => {
            set_swap_msg(ctx, app, "quote first (enter)".to_string());
            return;
        }
    };
    let quotes = rate.quotes.clone();
    let sel = app.quote_sel.min(quotes.len().saturating_sub(1));
    let provider = quotes
        .get(sel)
        .map(|q| q.provider.clone())
        .unwrap_or_else(|| rate.provider.clone());
    let (from, to) = (app.swap.from.to_lowercase(), app.swap.to.to_lowercase());
    let (from_net, to_net) = (
        app.swap.net_of(true, &app.swap_assets),
        app.swap.net_of(false, &app.swap_assets),
    );
    // Empty means the wallet's own address, but only when the payout is
    // XMR: any other coin needs an address this wallet cannot derive.
    // "Own address" is the receive pane's selection, so a swap can pay a
    // subaddress instead of always the main one.
    let payout = if !app.swap.payout_addr.trim().is_empty() {
        app.swap.payout_addr.trim().to_string()
    } else if to == "xmr" {
        app.shown_address()
    } else {
        String::new()
    };
    if payout.is_empty() {
        set_swap_msg(
            ctx,
            app,
            crate::trf!("a {} payout address is needed", to.to_uppercase()),
        );
        return;
    }
    // The pair's minimum rides with the quote. Creating below it is a
    // guaranteed refusal — a 400 whose body names no reason — so the
    // form says what the number should have been before the request is
    // spent. Partner minimums above the pair's own are still the
    // service's to refuse; the refusal now at least names the order.
    if rate.min_from > 0.0 && rate.amount_from < rate.min_from {
        set_swap_msg(
            ctx,
            app,
            crate::trf!(
                "{} is below the {} {} minimum",
                trim_num(rate.amount_from),
                trim_num(rate.min_from),
                from.to_uppercase()
            ),
        );
        return;
    }
    // Asked after the form's own checks: a client that cannot send is
    // not worth naming while the form still has a fixable mistake in it.
    // The rail is the quote's, not the pane's current choice: the number
    // on screen was offered by one service and must be taken up there.
    let rail = rate.rail;
    let router = swap::SwapRouter::new(cyphergoat_client(), swap::GhostSwap::from_env());
    if let Err(no_key) = router.require_ready(rail) {
        set_swap_msg(ctx, app, no_key);
        return;
    }
    let shared = ctx.shared.clone();
    shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg = "creating swap…".to_string();
    ctx.rt.spawn(async move {
        // A swap is not repeated (it is not idempotent), so the proxy is
        // checked rather than retried: a stopped Tor fails here in
        // milliseconds with its own name.
        let msg = match router
            .create(
                rail,
                &rate.trade_id,
                &from,
                &to,
                &from_net,
                &to_net,
                rate.amount_from,
                &payout,
                &provider,
                rate.rate_mode,
            )
            .await
        {
            Ok(trade) => {
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.swap_trade = Some(trade);
                sh.swap_just_created = true;
                sh.swap_msg.clear();
                return;
            }
            Err(e) => e,
        };
        shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg = msg;
    });
}

pub(super) fn swap_refresh(ctx: &Ctx) {
    let shared = ctx.shared.clone();
    // The trade's own rail decides who is asked, never the pane's current
    // choice: switching rails mid-swap must not send the status read to a
    // service that has never heard of this order.
    let (rail, id) = {
        let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        let Some(trade) = sh.swap_trade.clone() else {
            return;
        };
        if trade.trade_id.is_empty() {
            return;
        }
        (trade.rail, trade.trade_id)
    };
    let router = swap::SwapRouter::new(cyphergoat_client(), swap::GhostSwap::from_env());
    ctx.rt.spawn(async move {
        match router.status(rail, &id).await {
            Ok(trade) => {
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.swap_trade = Some(trade);
                sh.swap_msg.clear();
            }
            Err(e) if swap::order_not_found(&e) => {
                // The service has forgotten this order. Keeping the stub
                // on screen and in the saved list would only bring the
                // same error back at every launch, so drop both.
                let wallet_arc = shared.lock().ok().and_then(|sh| sh.wallet.clone());
                if let Some(w_arc) = wallet_arc {
                    let mut w = w_arc.lock().await;
                    if swap::remove_saved_order_from(&mut w.swap_history, rail, &id) {
                        let updated = w.swap_history.clone();
                        let _ = wallet::save(&w);
                        if let Ok(mut s) = shared.lock() {
                            s.swap_history = updated;
                        }
                    }
                }
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh
                    .swap_trade
                    .as_ref()
                    .is_some_and(|t| t.rail == rail && t.trade_id == id)
                {
                    sh.swap_trade = None;
                }
                sh.swap_msg.clear();
                sh.say(
                    Severity::Info,
                    format!(
                        "order {id} not found by {} — removed from saved orders",
                        rail.name()
                    ),
                );
            }
            Err(e) => {
                shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg = e;
            }
        }
    });
}

// --- local node ----------------------------------------------------------
