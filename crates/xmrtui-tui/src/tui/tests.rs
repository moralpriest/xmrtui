use super::*;

/// The card pads keys to 10 columns and first descriptions to 26; a
/// longer string pushes the next column sideways instead of wrapping,
/// which is how `/create · /restore` once ate its own row.
#[test]
fn help_rows_fit_their_columns() {
    for (k1, d1, k2, _) in HELP.iter().chain(HELP_LOCK) {
        assert!(k1.chars().count() <= 10, "key too wide: {k1}");
        assert!(d1.chars().count() <= 26, "description too wide: {d1}");
        assert!(k2.chars().count() <= 10, "key too wide: {k2}");
    }
}

/// The send tick obeys the same switch as the arrival cue: `/set sound
/// off` means neither plays.
#[test]
fn the_send_tick_follows_the_sound_setting() {
    let mut app = App::new();
    app.sound = true;
    app.on_sent();
    assert!(app.send_chime);
    let mut app = App::new();
    app.sound = false;
    app.on_sent();
    assert!(!app.send_chime);
}

#[test]
fn eta_text_switches_units() {
    assert_eq!(eta_text(Duration::from_secs(0)), "0s");
    assert_eq!(eta_text(Duration::from_secs(45)), "45s");
    assert_eq!(eta_text(Duration::from_secs(240)), "4m");
    assert_eq!(eta_text(Duration::from_secs(260)), "4m 20s");
    assert_eq!(eta_text(Duration::from_secs(3_600)), "1h");
    assert_eq!(eta_text(Duration::from_secs(4_320)), "1h 12m");
    assert_eq!(eta_text(Duration::from_secs(90_000)), "1d 1h");
}

/// The picker is a preview: walking it recolours the app, esc puts
/// back what was running, and only Enter keeps a palette.
#[test]
fn theme_picker_previews_live_and_only_enter_keeps() {
    let _guard = theme::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    theme::set("ember");
    let mut app = App::new();
    app.open_theme_picker();
    assert_eq!(app.theme_picker.unwrap().sel, theme::current());
    // A lap of the list comes back to the palette it started on.
    for _ in 0..theme::count() {
        app.theme_picker_move(1);
        assert_eq!(theme::current(), app.theme_picker.unwrap().sel);
    }
    assert_eq!(theme::palette().name, "ember");
    // Up from the first row wraps to the last one.
    app.theme_picker_move(-1);
    assert_eq!(theme::current(), theme::count() - 1);
    // Walking past a theme must not save it; esc is the undo.
    app.cancel_theme_picker();
    assert!(app.theme_picker.is_none());
    assert_eq!(theme::palette().name, "ember");

    app.open_theme_picker();
    app.theme_picker_move(3);
    let shown = theme::palette().name;
    assert_eq!(app.take_theme_picker(), Some(shown));
    assert_eq!(theme::palette().name, shown);
    theme::set("ember");
}

#[test]
fn rate_keeps_a_decimal_while_it_is_slow() {
    assert_eq!(rate_text(120.4), "120 blk/s");
    assert_eq!(rate_text(10.0), "10 blk/s");
    assert_eq!(rate_text(1.53), "1.5 blk/s");
    assert_eq!(rate_text(0.4), "0.4 blk/s");
}

#[test]
fn rate_needs_two_readings_and_resets_on_a_new_scan() {
    let mut r = ScanRate::default();
    let t0 = Instant::now();
    // The first reading has nothing to compare against.
    r.sample(t0, ScanPhase::Plain, 0);
    assert_eq!(r.per_sec, 0.0);
    // 100 blocks in two seconds is 50/s, and it is taken as-is:
    // damping the first measurement would understate a restore.
    r.sample(t0 + Duration::from_secs(2), ScanPhase::Plain, 100);
    assert!((r.per_sec - 50.0).abs() < 1e-6, "{}", r.per_sec);
    // A phase change is a different region at a different speed.
    r.sample(t0 + Duration::from_secs(4), ScanPhase::Backfill, 0);
    assert_eq!(r.per_sec, 0.0);
    r.sample(t0 + Duration::from_secs(6), ScanPhase::Backfill, 80);
    assert!(r.per_sec > 0.0);
    // A cursor that went backwards is a new scan, not a stall.
    r.sample(t0 + Duration::from_secs(8), ScanPhase::Backfill, 10);
    assert_eq!(r.per_sec, 0.0);
}

/// A node that stops answering must not leave a two-day estimate on
/// screen forever: with no movement the average decays on its own.
#[test]
fn a_stall_pulls_the_rate_down() {
    let mut r = ScanRate::default();
    let t0 = Instant::now();
    r.sample(t0, ScanPhase::Backfill, 0);
    r.sample(t0 + Duration::from_secs(2), ScanPhase::Backfill, 100);
    let fast = r.per_sec;
    for s in 1..=20 {
        r.sample(t0 + Duration::from_secs(2 + s), ScanPhase::Backfill, 100);
    }
    assert!(r.per_sec < fast * 0.5, "{} vs {fast}", r.per_sec);
}

fn row(hash: &str, height: u64, amount: u64, label: &str, note: Option<&str>) -> HistoryRow {
    HistoryRow {
        kind: '+',
        height,
        amount,
        tx_hash: hash.to_string(),
        label: label.to_string(),
        subaddress: None,
        sub_name: None,
        time: 0,
        fee: None,
        raw: None,
        tx_key: None,
        note: note.map(str::to_string),
        fiat: None,
        fiat_value: None,
    }
}

/// `/find` matches what the row shows and what the person wrote, and
/// nothing else — a filter that matches everything is not a filter.
#[test]
fn a_filter_matches_the_columns_and_the_note() {
    let r = row(
        "a1b2c3d4",
        2_845_098,
        2_500_000_000_000,
        "received",
        Some("rent march"),
    );
    assert!(history_matches(&r, "a1b2"), "hash prefix");
    assert!(history_matches(&r, "RECEIVED"), "case folds");
    assert!(history_matches(&r, "rent"), "note");
    assert!(history_matches(&r, "2845098"), "height");
    assert!(history_matches(&r, "main"), "address column");
    assert!(history_matches(&r, "2.5"), "amount as shown");
    assert!(!history_matches(&r, "salary"), "not present");
    assert!(history_matches(&r, "  "), "blank matches everything");
}

/// The address column shows the name and the index, and `/find` looks
/// through both: searching "rent" must find the payment even though
/// the chain knows nothing about the word.
#[test]
fn a_named_row_shows_and_searchs_by_its_name() {
    let mut r = row("a1b2", 10, 1_000, "received", None);
    r.subaddress = Some((0, 3));
    assert_eq!(r.sub_label(), "sub 3", "unlabelled, as before");
    r.sub_name = Some("rent".to_string());
    assert_eq!(r.sub_label(), "sub 3 rent");
    assert!(history_matches(&r, "rent"), "name searchable");
    assert!(history_matches(&r, "sub 3"), "index still there");
}

/// Filtering keeps the selected transaction selected while it
/// survives; when the filter hides it the list starts over and the
/// detail view closes — never a detail for an invisible row.
#[test]
fn a_filter_keeps_the_selection_on_its_own_transaction() {
    let rows = vec![
        row("aa11", 10, 1_000_000_000_000, "received", Some("rent")),
        row("bb22", 11, 2_000_000_000_000, "spent", None),
        row("cc33", 12, 3_000_000_000_000, "received", None),
        row("dd44", 13, 4_000_000_000_000, "spent", None),
    ];
    let mut app = App::new();
    app.hist_sel = 2; // cc33
    app.set_history(rows.clone());
    assert_eq!(
        app.view.history_total, 4,
        "the wallet's count, not the view's"
    );
    assert_eq!(app.hist_sel, 2, "no filter leaves the selection alone");

    // cc33 survives "received" but moves from index 2 to 1: the
    // selection follows the transaction, not the row number.
    app.hist_filter = Some("received".to_string());
    app.show_tx = true;
    app.set_history(rows.clone());
    assert_eq!(app.view.history.len(), 2);
    assert_eq!(app.hist_sel, 1, "the same transaction at its new index");
    assert!(app.show_tx, "still visible, so the detail stays");

    // A selection the filter hides clears to the top and closes.
    app.hist_filter = Some("rent".to_string());
    app.set_history(rows.clone());
    assert_eq!(app.view.history.len(), 1);
    assert_eq!(app.view.history[0].tx_hash, "aa11");
    assert_eq!(app.hist_sel, 0);
    assert!(!app.show_tx);

    // Nothing matches: an empty view, still safe to draw.
    app.hist_filter = Some("no such payment".to_string());
    app.set_history(rows.clone());
    assert!(app.view.history.is_empty());
    assert_eq!(app.hist_sel, 0);

    // Clearing puts every row back.
    app.hist_filter = None;
    app.set_history(rows);
    assert_eq!(app.view.history.len(), 4);
    assert_eq!(app.view.history_total, 4);
}

/// Both ends of the address, and a short string has no fingerprint to
/// offer — a verification line for something unverified is worse than
/// none.
#[test]
fn a_fingerprint_is_both_ends_of_the_address() {
    let addr = "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQ2rS4tU6vW9xY";
    assert_eq!(
        address_fingerprint(addr).expect("fingerprint"),
        "4AdUndXh…tU6vW9xY",
        "first and last eight characters, nothing in between"
    );
    assert_eq!(address_fingerprint("4AdUnd"), None, "too short to verify");
    assert_eq!(address_fingerprint(""), None);
}

/// A link goes to the explorer for the chain the wallet is on, and
/// testnet gets none rather than a URL that cannot answer.
#[test]
fn an_explorer_link_follows_the_network() {
    let hash = "a1b2";
    assert_eq!(
        explorer_url(0, hash).as_deref(),
        Some("https://xmrchain.net/tx/a1b2")
    );
    assert_eq!(
        explorer_url(1, hash).as_deref(),
        Some("https://stagenet.xmrchain.net/tx/a1b2")
    );
    assert_eq!(explorer_url(2, hash), None, "no testnet guess");
}

/// The asset list is the pair picker: what is typed filters ticker,
/// name and chain, and Enter takes the whole row — ticker *and*
/// chain, because `usdt` alone is not an asset.
#[test]
fn the_asset_list_takes_the_ticker_and_its_chain() {
    let mut app = App::new();
    app.unlocked = true;
    app.pane = Pane::Swap;
    app.swap.rate = Some(swap::Rate::default());

    app.open_asset_picker(SwapSide::Sell);
    assert!(app.asset_picker.is_some());
    assert_eq!(app.focus, None, "the list owns the keyboard");
    for c in "tron".chars() {
        app.asset_picker_type(c);
    }
    let rows = app.asset_rows();
    assert!(rows.iter().all(|a| a.matches("tron")), "{rows:?}");
    assert!(
        rows.iter()
            .any(|a| a.ticker == "usdt" && a.network == "tron"),
        "the chain finds the ticker: {rows:?}"
    );

    let sel = app
        .asset_rows()
        .iter()
        .position(|a| a.ticker == "usdt" && a.network == "tron")
        .expect("a usdt row on tron");
    app.asset_picker_goto(sel);
    let (side, asset) = app.take_asset_picker().expect("a pick");
    assert_eq!(side, SwapSide::Sell);
    assert_eq!(asset.network, "tron");
    assert_eq!(app.swap.from, "usdt");
    assert_eq!(app.swap.from_net, "tron");
    assert!(app.swap.rate.is_none(), "the old quote priced another pair");
    assert_eq!(app.focus, None);
}

/// ↑↓ on a sell or buy field walks the chains that ticker is offered
/// on; a single-chain ticker has nothing to walk and keeps still.
#[test]
fn the_arrows_walk_the_chains_of_a_multi_chain_ticker() {
    let mut app = App::new();
    app.unlocked = true;
    app.pane = Pane::Swap;
    app.swap.from = "usdt".to_string();
    app.focus = Some(Focus::SwFrom);

    let before = app.swap.net_of(true, &app.swap_assets);
    app.nav(1);
    let after = app.swap.net_of(true, &app.swap_assets);
    assert_ne!(before, after, "usdt is on more than one chain");
    assert_ne!(after, "usdt", "a chain id, not the ticker");

    // One chain: the arrows leave the field alone.
    app.swap.from = "xmr".to_string();
    app.swap.from_net.clear();
    app.nav(1);
    assert_eq!(app.swap.net_of(true, &app.swap_assets), "xmr");
    assert!(app.swap.from_net.is_empty());
}

/// Receive-to is a list, and it ends in the row that hands out a new
/// subaddress — the action that used to be a chord nobody knew.
#[test]
fn the_receive_to_list_ends_in_a_new_subaddress() {
    let mut app = App::new();
    app.unlocked = true;
    app.pane = Pane::Swap;
    app.swap.to = "xmr".to_string();
    app.view.known = 2;
    app.view.labels.insert((0, 1), "rent".to_string());

    let rows = app.payout_rows();
    assert_eq!(rows.len(), 4, "main, 0/1, 0/2, new: {rows:?}");
    assert_eq!(rows[0].1, PayoutChoice::Address(None));
    assert!(rows[1].0.contains("rent"), "the name is what is shown");
    assert_eq!(rows[3].1, PayoutChoice::New);

    app.receive_index = Some(0);
    app.open_payout_picker();
    app.payout_picker_move(-1);
    assert_eq!(app.take_payout_picker(), Some(PayoutChoice::New));
    assert!(app.payout_picker.is_none());
}

/// The payout field borrows the receive pane's selection: ↑↓ on it
/// walks main and the subaddresses, and choosing one replaces an
/// address typed by hand. Off XMR the arrows stay on the quote list,
/// because this wallet can only supply an XMR address.
#[test]
fn swap_payout_arrows_walk_the_wallets_addresses() {
    let mut app = App::new();
    app.unlocked = true;
    app.pane = Pane::Swap;
    app.swap.to = "xmr".to_string();
    app.view.known = 2;
    app.receive_index = Some(0);
    app.focus = Some(Focus::SwPayout);

    app.nav(1);
    assert_eq!(app.receive_index, Some(1), "main then sub 1");
    app.swap.payout_addr = "typed elsewhere".to_string();
    app.nav(1);
    assert_eq!(app.receive_index, Some(2));
    assert!(
        app.swap.payout_addr.is_empty(),
        "picking one of ours replaces the typed address"
    );

    app.nav(1);
    assert_eq!(app.receive_index, Some(2), "clamped to the last address");
    app.swap.to = "btc".to_string();
    app.nav(1);
    assert_eq!(app.receive_index, Some(2), "no own address for btc");
}

/// `^A` swaps what the `receive to` field shows: the name kept here
/// or the raw address. It is a display toggle, so neither the payout
/// buffer nor the selected address moves.
#[test]
fn the_payout_field_toggles_between_name_and_address() {
    let mut app = App::new();
    app.unlocked = true;
    app.swap.to = "xmr".to_string();
    app.view.known = 1;
    app.view.labels.insert((0, 1), "rent".to_string());
    app.receive_index = Some(1);
    assert_eq!(app.receive_label(), "sub 1 rent");

    assert!(!app.swap.show_payout_addr, "the name is what is shown");
    let msg = app.toggle_payout_addr();
    assert!(app.swap.show_payout_addr);
    assert!(msg.contains("address"), "{msg}");

    let msg = app.toggle_payout_addr();
    assert!(!app.swap.show_payout_addr);
    assert!(msg.contains("sub 1 rent"), "{msg}");
    assert_eq!(app.receive_index, Some(1));
    assert!(app.swap.payout_addr.is_empty());
}
