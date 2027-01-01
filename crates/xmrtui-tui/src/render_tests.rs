//! Render tests: the chrome and panes are layout, so layout is testable.
//!
//! `TestBackend` gives a real frame buffer, which is also the only
//! screenshot that works headless — run with `--nocapture` to see
//! exactly what a terminal would show.

use std::time::{Duration, Instant};

use ratatui::{backend::TestBackend, buffer::Buffer, layout::Position, style::Color, Terminal};
use zeroize::Zeroizing;

use xmrtui_core::wallet::AddressBalance;

use crate::tui::{
    App, Click, ContactForm, ContactPicker, Focus, HistSort, HistoryRow, Hit, OutputRow, Pane,
    WalletView,
};

/// Draw `app` at `w`x`h` and return the frame as text.
fn draw(app: &App, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).expect("terminal");
    term.draw(|f| app.draw(f)).expect("draw");
    buffer_text(term.backend().buffer())
}

/// `draw`, plus the caret the frame asked the terminal for.
fn draw_with_cursor(app: &App, w: u16, h: u16) -> (String, Option<Position>) {
    let mut term = Terminal::new(TestBackend::new(w, h)).expect("terminal");
    term.draw(|f| app.draw(f)).expect("draw");
    let at = term.get_cursor_position().ok();
    (buffer_text(term.backend().buffer()), at)
}

/// A point on the last frame that hits `want`, the way a pointer would
/// find it. Nothing here reads the hit list directly: the test clicks
/// where the frame says the target is.
fn find_hit(app: &App, w: u16, h: u16, want: impl Fn(Hit) -> bool) -> Option<(u16, u16)> {
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .find(|&(x, y)| app.hit_at(x, y).is_some_and(&want))
}

fn buffer_text(buf: &Buffer) -> String {
    let area = buf.area();
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The fixture times rendered the way the activity list does. They are
/// block timestamps shown in the machine's timezone, so the expected
/// text has to be computed rather than hard-coded.
fn local_short(secs: u64) -> String {
    let (_, month, day, hour, minute) = crate::tui::local_parts(secs);
    format!("{month:02}-{day:02} {hour:02}:{minute:02}")
}

fn local_long(secs: u64) -> String {
    let (year, month, day, hour, minute) = crate::tui::local_parts(secs);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} local")
}

fn unlocked() -> App {
    let mut app = App::new();
    app.unlocked = true;
    app.view = WalletView {
        loaded: true,
        address: "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQ2rS4tU6vW9xY".to_string(),
        active_account: 0,
        account_label: None,
        balance: 14_483_100_000_000,
        unlocked: 2_000_000_000_000,
        scanned: 2_845_100,
        partial: false,
        phase: xmrtui_core::wallet::ScanPhase::Plain,
        scan_pct: 99,
        tip: 2_845_102,
        // The tip was just read from the node: the fixture is a live
        // connection, not a frozen one.
        tip_seen: Some(Instant::now()),
        rate: 0.0,
        rate_known: false,
        eta: None,
        history: vec![
            HistoryRow {
                kind: '+',
                height: 2_845_098,
                amount: 2_000_000_000_000,
                fiat: None,
                fiat_value: None,
                tx_hash: "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90"
                    .to_string(),
                label: "received".to_string(),
                subaddress: None,
                sub_name: None,
                time: 1_700_000_000,
                fee: None,
                raw: None,
                tx_key: None,
                note: None,
            },
            HistoryRow {
                kind: '-',
                height: 2_840_010,
                amount: 500_000_000_000,
                fiat: None,
                fiat_value: None,
                tx_hash: "0f9e8d7c6b5a493827160f5e4d3c2b1a09f8e7d6c5b4a39281706f5e4d3c2b1a0"
                    .to_string(),
                label: "spent".to_string(),
                subaddress: None,
                sub_name: None,
                time: 1_699_900_000,
                fee: None,
                raw: None,
                tx_key: None,
                note: None,
            },
        ],
        // 12.4831 on the main address, 2 on a subaddress the CLI handed
        // out: the two add up to the balance above.
        holdings: vec![
            AddressBalance {
                subaddress: None,
                amount: 12_483_100_000_000,
            },
            AddressBalance {
                subaddress: Some((0, 12)),
                amount: 2_000_000_000_000,
            },
        ],
        selected_address: None,
        // Nothing handed out yet: the pane starts on the main address.
        receive_address: String::new(),
        receive_addresses: Vec::new(),
        issued: 0,
        known: 0,
        history_total: 2,
        labels: Default::default(),
        outputs: Vec::new(),
        frozen_balance: 0,
        fiat_on: false,
        fiat: None,
        fiat_balance: None,
        xmr_price: None,
    };
    app.daemon.url = "http://node.sethforprivacy.com:18089".to_string();
    app.daemon.height = 2_845_102;
    app.daemon.scanned = 2_845_100;
    app
}

#[test]
fn chrome_shows_identity_network_and_every_pane() {
    let app = unlocked();
    let out = draw(&app, 100, 24);
    let row = out.lines().next().expect("title row");
    assert!(row.contains("xmrtui"), "title: {row:?}");
    assert!(row.contains("Mainnet"), "network: {row:?}");
    assert!(row.contains("tip 2,845,102"), "tip: {row:?}");
    assert!(out.contains("type /"), "dashboard prompt:\n{out}");
    assert!(!out.contains("1 Balance"), "no tab bar:\n{out}");
    assert!(!out.contains("2 Send"), "send stays behind /:\n{out}");
}

/// The lock card names the running version in the top-right corner of its
/// border, opposite the `xmrtui` title on the same line. The unlocked
/// dashboard has no launch card.
#[test]
fn launch_page_shows_the_version_in_the_top_right_corner() {
    let version = format!("v{}", env!("CARGO_PKG_VERSION"));
    let app = App::new();
    for (w, h) in [(100, 24), (48, 24)] {
        let out = draw(&app, w, h);
        let border = out
            .lines()
            .find(|l| l.contains('╭') && l.contains("xmrtui"))
            .expect("launch card border");
        assert!(
            border.contains(&version),
            "version on the card border ({w} cols): {border:?}"
        );
        let title_at = border.find("xmrtui").expect("title");
        let version_at = border.find(&version).expect("version");
        assert!(
            version_at > title_at,
            "version sits opposite the title: {border:?}"
        );
    }

    let unlocked = unlocked();
    let out = draw(&unlocked, 100, 24);
    assert!(!out.contains(&version), "unlocked dashboard: {out}");
}

/// The unlocked chrome names the node next to the sync state, and the
/// hero line names it too. The lock screen already has its own node row.
#[test]
fn the_unlocked_chrome_names_the_connected_node() {
    let app = unlocked();
    let out = draw(&app, 100, 24);
    let title = out.lines().next().expect("title row");
    assert!(title.contains("seth"), "title names the node: {title:?}");
    let hero = out
        .lines()
        .find(|l| l.contains("unlocked"))
        .expect("hero line");
    assert!(hero.contains("seth"), "hero names the node: {hero:?}");

    // The local child shares its default URL with the catalogue's
    // `localhost` row; only a running child makes it `local`.
    let mut local = unlocked();
    local.local_running = true;
    local.daemon.url = xmrtui_core::local::rpc_url(local.network_name()).to_string();
    let out = draw(&local, 100, 24);
    let title = out.lines().next().unwrap();
    assert!(title.contains("· local"), "local child: {title:?}");
    assert!(
        !title.contains("localhost"),
        "not the catalogue row: {title:?}"
    );

    // A hand-typed host has no label: it keeps its host, clipped, and
    // does not push the tip out of the row.
    let mut custom = unlocked();
    custom.daemon.url = "http://some.very.long.host.example.invalid:18081".to_string();
    let title = draw(&custom, 100, 24).lines().next().unwrap().to_string();
    assert!(
        title.contains("some.very.long.host"),
        "custom host: {title:?}"
    );
    assert!(title.contains("tip 2,845,102"), "tip kept: {title:?}");

    // Below 56 columns the label gives way so the numbers stay.
    let narrow = draw(&app, 48, 24);
    let title = narrow.lines().next().unwrap();
    assert!(!title.contains("seth"), "narrow drops the label: {title:?}");
}

/// A synced wallet still names its node, so `up to date` says which
/// node says so.
#[test]
fn the_hero_names_the_node_beside_up_to_date() {
    let mut app = unlocked();
    app.daemon.status = crate::daemon::ConnStatus::Ready;
    app.view.scanned = app.view.tip + 1;
    let hero = draw(&app, 100, 40)
        .lines()
        .find(|l| l.contains("unlocked"))
        .expect("hero line")
        .to_string();
    assert!(hero.contains("up to date"), "status: {hero:?}");
    assert!(hero.contains("seth"), "node: {hero:?}");
}

#[test]
fn hero_status_tracks_the_chain_not_just_an_open_wallet() {
    // An open wallet with no daemon has no chain to be current with.
    let mut app = unlocked();
    app.daemon.url.clear();
    app.view.tip = 0;
    app.view.scanned = 0;
    let out = draw(&app, 100, 40);
    let hero = out
        .lines()
        .find(|l| l.contains("unlocked"))
        .expect("hero line");
    assert!(hero.contains("no daemon"), "hero no daemon: {hero:?}");
    assert!(!out.contains("up to date"), "nothing is current:\n{out}");

    // While blocks remain, the hero must not claim completion.
    let mut app = unlocked();
    let out = draw(&app, 100, 40);
    let hero = out
        .lines()
        .find(|l| l.contains("unlocked"))
        .expect("hero line");
    assert!(hero.contains("syncing"), "hero syncing: {hero:?}");
    assert!(!out.contains("up to date"), "still behind:\n{out}");

    // A failed daemon is offline, not up to date.
    app.daemon.status = crate::daemon::ConnStatus::Failed;
    app.daemon.error = "connection refused".to_string();
    let out = draw(&app, 100, 40);
    assert!(out.contains("daemon offline"), "offline hero:\n{out}");
    assert!(
        !out.contains("up to date"),
        "offline is not current:\n{out}"
    );

    // `scanned` is exclusive: having the tip block means reaching tip + 1.
    let mut app = unlocked();
    app.view.scanned = app.view.tip + 1;
    let out = draw(&app, 100, 40);
    let hero = out
        .lines()
        .find(|l| l.contains("unlocked"))
        .expect("hero line");
    assert!(hero.contains("up to date"), "caught up hero: {hero:?}");
}

/// Being past the tip only counts as synced while that tip is recent.
/// A height nobody has re-read goes stale within a block, and against it
/// `scanned > tip` stays true forever — the exact shape of a sync that
/// lies about being at the chain head.
#[test]
fn a_stale_tip_is_never_called_synced() {
    let mut app = unlocked();
    app.view.scanned = app.view.tip + 1;
    app.view.tip_seen = Some(Instant::now() - Duration::from_secs(600));
    app.daemon.synced = false;
    app.daemon.tip_stale = true;
    let out = draw(&app, 100, 40);
    assert!(
        !out.contains("up to date"),
        "stale tip is not the head:\n{out}"
    );
    assert!(!out.contains("synced"), "no synced claim:\n{out}");
    let title = out.lines().next().unwrap().to_string();
    assert!(
        title.contains("tip 10m old"),
        "title says how old: {title:?}"
    );
    let hero = out
        .lines()
        .find(|l| l.contains("unlocked"))
        .expect("hero line");
    assert!(
        hero.contains("checking tip"),
        "hero is not up to date: {hero:?}"
    );

    // The same wallet, one fresh read later, is genuinely current — the
    // claim is being gated on the reading, not removed.
    app.view.tip_seen = Some(Instant::now());
    app.daemon.tip_stale = false;
    app.daemon.synced = true;
    let out = draw(&app, 100, 40);
    assert!(out.contains("up to date"), "fresh tip:\n{out}");
    assert!(!out.contains("old"), "no age on a fresh tip:\n{out}");
}

#[test]
fn node_pane_says_how_daemons_are_reached() {
    use xmrtui_core::tor::Mode;
    let mut app = unlocked();
    app.set_pane(Pane::Node);
    app.tor = Mode::Off;
    let out = draw(&app, 100, 40);
    assert!(out.contains("tor off"), "mode shown:\n{out}");
    assert!(out.contains("stormycloud-tor"), "onion row listed:\n{out}");
    // An onion row is marked, so the list itself says what needs Tor.
    assert!(out.contains("tor "), "onion rows carry the mark:\n{out}");

    app.tor = Mode::On;
    let out = draw(&app, 100, 40);
    assert!(out.contains("tor on"), "mode shown:\n{out}");
    assert!(out.contains("socks"), "the proxy is named:\n{out}");
    assert!(out.contains("r re-tests"), "the key is on screen:\n{out}");
    assert!(out.contains("n nets"), "the filter key too:\n{out}");
    // The net column names its own key, so the filter is findable from
    // the table alone — the dim lines under it can fall off a short
    // terminal.
    assert!(
        out.contains("net · n"),
        "the column says how to filter:\n{out}"
    );

    // A probe answer sits on the row it was measured for, and a refused
    // node says so instead of showing a phantom height.
    let list = xmrtui_core::nodes::for_network_idx(app.network_idx);
    app.node_health = vec![
        crate::tui::NodeHealth {
            url: list[1].url(),
            ms: 842,
            height: 3_817_846,
            error: String::new(),
        },
        crate::tui::NodeHealth {
            url: list[2].url(),
            ms: 0,
            height: 0,
            error: "connection refused".to_string(),
        },
    ];
    let out = draw(&app, 100, 40);
    assert!(
        out.contains("842ms · 3,817,846"),
        "latency + height:\n{out}"
    );
    assert!(out.contains("connection refus"), "failure named:\n{out}");

    // A connected onion daemon says its route in the pane and the chrome.
    app.daemon.url = "http://abc.onion:18081".to_string();
    app.daemon.status = crate::daemon::ConnStatus::Ready;
    app.tor = Mode::Only;
    let out = draw(&app, 100, 40);
    assert!(out.contains("via tor"), "route named:\n{out}");
    assert!(
        out.contains("clearnet daemons refused"),
        "only mode is explicit:\n{out}"
    );
}

/// One list, every network: the open network's rows first, then the
/// others under a `net` tag. A stagenet host on a mainnet screen would
/// otherwise look like a host that is simply not answering.
#[test]
fn the_node_pane_lists_every_network_under_a_tag() {
    let mut app = App::new();
    app.lock_pane = Some(Pane::Node);
    app.network_idx = 1;
    let out = draw(&app, 110, 40);
    assert!(out.contains("net"), "the column is named:\n{out}");
    assert!(out.contains("boldsuck"), "a stagenet row:\n{out}");
    assert!(out.contains("stormycloud-tor"), "a mainnet row:\n{out}");
    assert!(out.contains("stage"), "the tag:\n{out}");
    assert!(out.contains("main"), "the other tag:\n{out}");
    // The open network heads the list, so a default highlight still
    // starts on a node this network can use.
    let stage = out.find("boldsuck").expect("stagenet row");
    let main = out.find("stormycloud-tor").expect("mainnet row");
    assert!(stage < main, "stagenet first:\n{out}");
}

/// The local row reports the child's own height: a node that is still
/// syncing says how far it has got, which the wallet's tip cannot — the
/// wallet is deliberately still on a remote while that happens.
#[test]
fn local_node_row_shows_its_sync_progress() {
    let mut app = unlocked();
    app.set_pane(Pane::Node);
    // No child: the row is a door, not a status.
    let out = draw(&app, 100, 40);
    assert!(out.contains("on demand"), "not running:\n{out}");

    // A child behind the wallet's node is catching up, and says by how much.
    app.local_running = true;
    app.local_tip = Some(1_250_000);
    app.daemon.height = 5_000_000;
    app.daemon.url = "http://some.remote:18081".to_string();
    let out = draw(&app, 100, 40);
    assert!(out.contains("25% · 1,250,000"), "progress:\n{out}");

    // Caught up and dialled, the height stands on its own.
    app.local_tip = Some(5_000_000);
    app.daemon.url = xmrtui_core::local::rpc_url(app.network_name());
    app.daemon.status = crate::daemon::ConnStatus::Ready;
    // Height and peer count, so a caught-up node with no peers is told
    // apart from one that is simply waiting.
    app.local_info = Some(xmrtui_core::local::LocalInfo {
        height: 5_000_000,
        target: 0,
        synced: true,
        busy: false,
        peers_out: 0,
        peers_in: 0,
        peers_reported: true,
        db_bytes: 0,
        tx_pool: 0,
        version: "0.18.4.3-release".to_string(),
        uptime: 0,
    });
    let out = draw(&app, 100, 40);
    assert!(
        out.contains("5,000,000 · 0p"),
        "a real zero is shown:\n{out}"
    );
    assert!(out.contains("● connected"), "connected:\n{out}");

    // A daemon that does not count its peers has not measured zero, so the
    // row says nothing about peers rather than inventing one.
    app.local_info.as_mut().unwrap().peers_reported = false;
    let out = draw(&app, 100, 40);
    assert!(out.contains("5,000,000"), "tip still shown:\n{out}");
    assert!(!out.contains("0p"), "no made-up zero:\n{out}");
}

/// `/miner`: stopped shows the door and the caveat; a live run shows the
/// template it is working and the rate it is measuring, not a guess.
#[test]
fn miner_pane_shows_state_template_and_rate() {
    let mut app = unlocked();
    app.set_pane(Pane::Miner);
    let out = draw(&app, 100, 40);
    assert!(out.contains("miner"), "title:\n{out}");
    assert!(out.contains("stopped"), "no run yet:\n{out}");
    assert!(
        out.contains("enter starts the search"),
        "the door is named:\n{out}"
    );
    assert!(
        out.contains("public node may refuse"),
        "the caveat is named:\n{out}"
    );

    app.miner_running = true;
    app.miner_threads = 4;
    app.miner_height = Some(3_195_018);
    app.miner_difficulty = 283_305_047_039;
    app.miner_reward = 600_000_000_000;
    app.miner_hashrate = 12_345.0;
    app.miner_hashes = 9_876_543;
    app.miner_total_hashes = 19_876_543;
    app.miner_phase = "searching".to_string();
    app.miner_workers_alive = 3;
    app.miner_seed_height = 3_194_880;
    app.miner_seed_hash = [0xAB; 32];
    app.miner_prev_hash = [0xCD; 32];
    app.miner_reserved_offset = 131;
    app.miner_templates = 7;
    app.miner_rejected = 1;
    app.miner_last_block = Some("deadbeef".repeat(8));
    app.miner_elapsed = std::time::Duration::from_secs(3661);
    app.miner_template_elapsed = std::time::Duration::from_secs(125);
    let out = draw(&app, 100, 40);
    assert!(out.contains("mining"), "live state:\n{out}");
    assert!(out.contains("3,195,018"), "height:\n{out}");
    assert!(out.contains("283,305,047,039"), "difficulty:\n{out}");
    assert!(out.contains("0.6 XMR"), "reward:\n{out}");
    assert!(out.contains("12,345 H/s"), "hashrate:\n{out}");
    assert!(out.contains("9,876,543"), "hashes tried:\n{out}");
    assert!(out.contains("searching"), "phase:\n{out}");
    assert!(out.contains("3 of 4"), "workers alive:\n{out}");
    assert!(out.contains("3,086 H/s"), "per-thread rate:\n{out}");
    assert!(out.contains("expected"), "expected wait:\n{out}");
    assert!(out.contains("19,876,543"), "run-total hashes:\n{out}");
    assert!(out.contains("1h 1m"), "run elapsed:\n{out}");
    assert!(out.contains("2m 5s"), "template elapsed:\n{out}");
    assert!(out.contains("3,194,880"), "seed height:\n{out}");
    assert!(out.contains("abababababababab"), "seed hash:\n{out}");
    assert!(out.contains("cdcdcdcdcdcdcdcd"), "prev hash:\n{out}");
    assert!(out.contains("reserved"), "reserved offset label:\n{out}");
    assert!(out.contains("rejected"), "rejected label:\n{out}");
    assert!(out.contains("deadbeefdeadbeef"), "last block:\n{out}");

    app.miner_found = 2;
    app.miner_error = Some("connection refused".to_string());
    let out = draw(&app, 100, 40);
    assert!(out.contains("2 blocks"), "found count:\n{out}");
    assert!(
        out.contains("connection refused"),
        "the error is shown:\n{out}"
    );
}

/// `/local`: the one row's worth of status, with room for the numbers and
/// the paths that explain a start which has not answered yet.
#[test]
fn local_pane_shows_state_height_and_where_the_chain_lives() {
    let mut app = unlocked();
    app.set_pane(Pane::Local);
    let out = draw(&app, 100, 40);
    assert!(out.contains("local node"), "title:\n{out}");
    assert!(out.contains("stopped"), "no child yet:\n{out}");
    assert!(
        out.contains("enter starts cuprate here"),
        "the door is named:\n{out}"
    );
    assert!(
        out.contains(&xmrtui_core::local::data_dir().display().to_string()),
        "chain path:\n{out}"
    );
    // No unit in the App's default state: the row names the key that
    // installs one instead of guessing at the machine's systemd.
    assert!(
        out.contains("not installed — s installs it"),
        "service row:\n{out}"
    );

    // Syncing on a remote's target: the distance is the point.
    app.local_running = true;
    app.local_tip = Some(1_250_000);
    app.local_up = Some(Duration::from_secs(125));
    app.daemon.height = 5_000_000;
    let out = draw(&app, 100, 40);
    assert!(out.contains("syncing"), "state:\n{out}");
    assert!(out.contains("25%"), "percent:\n{out}");
    assert!(
        out.contains("1,250,000 of 5,000,000"),
        "height against the target:\n{out}"
    );
    assert!(out.contains("2m 5s"), "how long it has been up:\n{out}");

    // Running with no answer is not "still starting" for ever: the error
    // the read produced is what the pane has to show.
    app.local_tip = None;
    app.local_error = Some("timed out".to_string());
    let out = draw(&app, 100, 40);
    assert!(out.contains("rpc: timed out"), "why no height:\n{out}");
}

/// A node under systemd has no handle in this process, but it is the same
/// node: the pane must report its height, peers and steps rather than call
/// it stopped, and point at the log systemd leaves it.
#[test]
fn local_pane_reports_a_systemd_node_as_running() {
    let mut app = unlocked();
    app.set_pane(Pane::Local);
    app.local_service = xmrtui_core::local::ServiceState {
        installed: true,
        enabled: true,
        active: true,
    };
    app.local_service_active = true;
    app.local_child = false;
    app.local_running = true;
    app.local_tip = Some(2_000_000);
    app.daemon.height = 4_000_000;
    app.local_info = Some(xmrtui_core::local::LocalInfo {
        height: 2_000_000,
        target: 0,
        synced: false,
        busy: true,
        // cuprated does not count connections yet: the pane says so.
        peers_out: 0,
        peers_in: 0,
        peers_reported: false,
        db_bytes: 0,
        tx_pool: 0,
        version: "0.1.0-preview".to_string(),
        uptime: 0,
    });
    app.local_log = vec!["INFO p2p: peer connected".to_string()];
    let out = draw(&app, 100, 40);
    assert!(
        out.contains("running — s reports it"),
        "service row:\n{out}"
    );
    assert!(!out.contains("stopped"), "a unit is a running node:\n{out}");
    assert!(out.contains("syncing"), "state:\n{out}");
    assert!(
        out.contains("2,000,000 of 4,000,000"),
        "height and target:\n{out}"
    );
    assert!(out.contains("peers unknown"), "peers:\n{out}");
    assert!(out.contains("INFO p2p: peer connected"), "steps:\n{out}");
    // The unit's output is in the journal, so the pane names the tracing
    // files the poll actually reads instead of the child's stdout log.
    let net = app.network_name().to_lowercase();
    assert!(
        out.contains(&xmrtui_core::local::node_log_dir(&net).display().to_string()),
        "service log dir:\n{out}"
    );
    // `x` kills this app's child only; a unit would come back at login.
    assert!(!out.contains("x stop"), "stop is not offered:\n{out}");
}

/// A caught-up wallet has nothing left to measure, and the first moment of
/// a scan has nothing measured *yet*. Neither is a stall, which is what the
/// word is for.
#[test]
fn a_finished_or_unmeasured_wallet_never_reads_as_stalled() {
    let mut app = unlocked();
    app.view.tip = 3_000_000;
    app.view.scanned = 3_000_001;
    app.view.partial = false;
    app.view.rate = 0.0;
    app.view.rate_known = true;
    let out = draw(&app, 100, 30);
    assert!(!out.contains("stalled"), "no false stall:\n{out}");
    assert!(out.contains("● synced"), "still synced:\n{out}");

    // A wallet that is behind but has not been sampled yet says nothing
    // about speed rather than claiming a stall.
    app.view.scanned = 2_999_000;
    app.view.rate_known = false;
    let out = draw(&app, 100, 30);
    assert!(!out.contains("stalled"), "unmeasured:\n{out}");

    // Measured zero while behind is a real stall, and says so.
    app.view.rate_known = true;
    let out = draw(&app, 100, 30);
    assert!(out.contains("stalled"), "a real stall says so:\n{out}");
}

/// `/local` reports what the child itself says — peers, chain size, pool —
/// and the steps from its log, not only a height.
#[test]
fn the_local_pane_reports_peers_chain_size_and_steps() {
    let mut app = unlocked();
    app.set_pane(Pane::Local);
    app.local_running = true;
    app.local_tip = Some(3_000_000);
    app.local_info = Some(xmrtui_core::local::LocalInfo {
        height: 3_000_000,
        target: 0,
        synced: true,
        busy: false,
        peers_out: 8,
        peers_in: 4,
        peers_reported: true,
        db_bytes: 3 * 1024 * 1024 * 1024,
        tx_pool: 7,
        version: "0.1.0-preview".to_string(),
        uptime: 0,
    });
    app.local_log = vec![
        "INFO Starting blockchain syncer".to_string(),
        "INFO Successfully added block height=3821500".to_string(),
    ];
    let out = draw(&app, 110, 40);
    assert!(out.contains("synced · 12 peers"), "state:\n{out}");

    // cuprated reports the counters as placeholders, not as zero peers.
    app.local_info.as_mut().unwrap().peers_reported = false;
    let out = draw(&app, 110, 40);
    assert!(
        out.contains("synced · peers unknown"),
        "placeholder:\n{out}"
    );
    assert!(
        out.contains("does not count peers yet"),
        "the unknown is explained:\n{out}"
    );
    app.local_info.as_mut().unwrap().peers_reported = true;
    assert!(out.contains("3.0 GiB"), "chain size:\n{out}");
    assert!(out.contains("0.1.0-preview"), "version:\n{out}");
    assert!(out.contains("steps"), "steps heading:\n{out}");
    assert!(
        out.contains("Successfully added block height=3821500"),
        "log tail:\n{out}"
    );
}

/// The node settings card is the config file, row by row. A value that is
/// not TOML is refused with the reason instead of written, and esc in edit
/// mode cancels the field rather than the card.
#[test]
fn node_settings_are_edited_in_place_and_bad_values_are_refused() {
    use crate::tui::NodeOpts;
    use xmrtui_core::local::Setting;
    let mut app = unlocked();
    app.set_pane(Pane::Local);
    app.node_opts = Some(NodeOpts {
        rows: vec![
            Setting {
                key: "fast_sync".to_string(),
                value: "true".to_string(),
            },
            Setting {
                key: "p2p.clear_net.p2p_port".to_string(),
                value: "\"Default\"".to_string(),
            },
        ],
        sel: 1,
        edit: None,
        error: None,
    });
    let out = draw(&app, 110, 34);
    assert!(out.contains("node settings"), "card:\n{out}");
    assert!(out.contains("p2p.clear_net.p2p_port"), "rows:\n{out}");
    assert!(out.contains("enter edit"), "hint:\n{out}");

    // Enter starts on the current value, so a small change is a small edit.
    app.opts_start_edit();
    assert_eq!(
        app.node_opts.as_ref().unwrap().edit.as_deref(),
        Some("\"Default\"")
    );
    app.opts_backspace();
    app.opts_type('1');
    assert!(app.node_opts.as_ref().unwrap().edit.is_some());
    // esc cancels the field, not the card.
    app.opts_cancel_edit();
    let opts = app.node_opts.as_ref().unwrap();
    assert!(opts.edit.is_none() && opts.sel == 1);

    // A value that is not TOML never reaches the file.
    app.node_opts.as_mut().unwrap().edit = Some("not a value".to_string());
    app.opts_commit();
    assert!(app.node_opts.as_ref().unwrap().error.is_some());
}

#[test]
fn node_pane_blames_tor_when_the_proxy_is_missing() {
    use xmrtui_core::tor::{Mode, NOT_RUNNING};
    let mut app = unlocked();
    app.set_pane(Pane::Node);
    app.tor = Mode::On;
    // A dead proxy refuses the local connection, which on its own reads
    // as the daemon being offline. The pane should name Tor instead.
    app.daemon.error = NOT_RUNNING.to_string();
    let out = draw(&app, 120, 40);
    assert!(
        out.contains("tor not running — nothing listening on socks"),
        "proxy blamed:\n{out}"
    );
    assert!(
        !out.contains("tor on · socks"),
        "mode line replaced:\n{out}"
    );

    // Once the error is gone the ordinary mode line comes back.
    app.daemon.error.clear();
    let out = draw(&app, 120, 40);
    assert!(out.contains("tor on · socks"), "mode line returns:\n{out}");
    assert!(!out.contains(NOT_RUNNING), "no stale hint:\n{out}");

    // A failed re-test carries the same signal on its onion rows.
    let onion = xmrtui_core::nodes::for_network_idx(app.network_idx)
        .iter()
        .find(|r| r.onion())
        .expect("an onion row")
        .url();
    app.node_health = vec![crate::tui::NodeHealth {
        url: onion,
        ms: 0,
        height: 0,
        error: NOT_RUNNING.to_string(),
    }];
    let out = draw(&app, 120, 40);
    assert!(
        out.contains("tor not running — nothing listening on socks"),
        "hint from a probe:\n{out}"
    );
}

#[test]
fn title_names_the_connection_state() {
    use crate::daemon::ConnStatus;
    // No URL, no tip: nothing dialled yet.
    let app = App::new();
    let out = draw(&app, 100, 24);
    assert!(out.lines().next().unwrap().contains("○ no daemon"));
    assert!(!out.contains("syncing 0%"), "no phantom progress:\n{out}");
    // URL set, no tip: still dialling — a host, never a percentage.
    let mut app = App::new();
    app.daemon.url = "http://node.sethforprivacy.com:18089".to_string();
    app.daemon.status = ConnStatus::Connecting;
    let out = draw(&app, 100, 24);
    let title = out.lines().next().unwrap().to_string();
    assert!(title.contains("connecting"), "in-flight:\n{out}");
    assert!(!out.contains("syncing 0%"), "no phantom progress:\n{out}");
    // Failed: the reason, in the title, with the URL behind it.
    app.daemon.status = ConnStatus::Failed;
    app.daemon.error = "connection refused".to_string();
    let out = draw(&app, 100, 24);
    let title = out.lines().next().unwrap().to_string();
    assert!(title.contains("✗ connection refused"), "failed:\n{out}");
    assert!(!out.contains("syncing"), "a failure is not sync:\n{out}");
    // A tip with no wallet open: connected, never a percentage —
    // `scanned` is 0 until a wallet exists, so any ratio would be 0%.
    let mut app = unlocked();
    app.unlocked = false;
    app.daemon.url = "http://node.sethforprivacy.com:18089".to_string();
    app.daemon.status = crate::daemon::ConnStatus::Ready;
    let out = draw(&app, 100, 40);
    let title = out.lines().next().unwrap().to_string();
    assert!(title.contains("● connected"), "locked:\n{title}");
    assert!(
        !out.contains("syncing"),
        "nothing syncs without a wallet:\n{out}"
    );
    assert!(out.contains("tip 2,845,102"), "tip still shown:\n{out}");
    assert!(!out.contains("scanned"), "no phantom scanned 0:\n{out}");
    // A real tip plus an open wallet is the only thing that earns a
    // percentage.
    app.unlocked = true;
    let out = draw(&app, 100, 40);
    let title = out.lines().next().unwrap().to_string();
    assert!(title.contains("syncing 99%"), "real progress:\n{title}");
}

/// The fiat rate is public data on the right of the title and survives a
/// narrow row: chain counters can yield, but the rate should not vanish
/// just because `tip`/`scanned` are long.
#[test]
fn the_title_quotes_a_fiat_rate_when_one_is_known() {
    let mut app = unlocked();
    let out = draw(&app, 100, 24);
    assert!(!out.contains("1 XMR ≈"), "no rate, no label:\n{out}");

    app.view.fiat = Some("1 XMR ≈ $123.40".to_string());
    let out = draw(&app, 100, 24);
    assert!(out.contains("1 XMR ≈ $123.40"), "rate on the title:\n{out}");
    assert!(
        out.lines().next().unwrap().contains("tip 2,845,102"),
        "chain facts stay:\n{out}"
    );

    let narrow = draw(&app, 80, 24);
    assert!(
        narrow.contains("1 XMR ≈ $123.40"),
        "the price stays on a narrow title:\n{narrow}"
    );

    // Even with a long unlisted node host and an aged quote at 80 cols,
    // the title drops the node suffix before sacrificing the fiat quote.
    app.daemon.url = "http://very-long-monero-daemon-host.example.com:18081".to_string();
    app.view.fiat = Some("1 XMR ≈ $123.40 (22m)".to_string());
    let long_node = draw(&app, 80, 24);
    assert!(
        long_node.contains("1 XMR ≈ $123.40 (22m)"),
        "the price survives a long node name:\n{long_node}"
    );
}

/// Enabling fiat flips the footer hint to `f fiat off` immediately, even
/// before the first quote arrives, so pressing `f` never contradicts the hint.
#[test]
fn footer_shows_fiat_off_while_enabled_and_waiting_for_quote() {
    let mut app = unlocked();
    app.view.fiat_on = true;
    app.view.fiat = None;
    let out = draw(&app, 100, 24);
    assert!(
        out.contains("f fiat off"),
        "enabled fiat shows off toggle even before first quote:\n{out}"
    );
    assert!(
        !out.contains("f fiat on"),
        "must not tell user to turn fiat on when already on:\n{out}"
    );
}

#[test]
fn balance_pane_shows_money_address_and_activity() {
    let app = unlocked();
    // 40 rows: the 18-row mark leaves room for activity. A 24-row
    // terminal still shows the balance, just not the list.
    let out = draw(&app, 100, 40);
    assert!(out.contains("14.4831 XMR"), "balance:\n{out}");
    assert!(out.contains("unlocked"), "unlocked row:\n{out}");
    assert!(out.contains("address"), "address row:\n{out}");
    assert!(out.contains("Recent activity · 2"), "activity head:\n{out}");
    // Amount column is right-aligned and grouped, direction glyphs differ.
    assert!(out.contains("▲"), "in glyph:\n{out}");
    assert!(out.contains("▼"), "out glyph:\n{out}");
    assert!(
        out.contains(&local_short(1_700_000_000)),
        "dated row:\n{out}"
    );
}

/// Each row says what that payment was worth, at the same quote as the
/// title and the hero. The column takes the hash's place rather than
/// squeezing it: a clipped hash only confirms a row already picked, and
/// the full one is in the detail view.
#[test]
fn activity_rows_quote_what_each_payment_was_worth() {
    let mut app = unlocked();
    app.view.fiat = Some("1 XMR ≈ CA$100.00".to_string());
    app.view.history[0].fiat = Some("CA$2,000.00".to_string());
    app.view.history[1].fiat = Some("CA$500.00".to_string());
    let out = draw(&app, 100, 40);
    assert!(out.contains("CA$2,000.00"), "received worth:\n{out}");
    assert!(out.contains("CA$500.00"), "spent worth:\n{out}");
    assert!(out.contains("fiat"), "fiat column head:\n{out}");
    assert!(!out.contains("hash"), "the hash column gave way:\n{out}");

    // Standard 80-column terminals stack the cards so the activity table keeps
    // enough width to display the fiat column too.
    let cols80 = draw(&app, 80, 40);
    assert!(
        cols80.contains("CA$2,000.00"),
        "80-col terminal keeps activity fiat column:\n{cols80}"
    );

    // A narrow card has no room for a fifth column, so it shows the four
    // that always fit rather than a half-cut number.
    let narrow = draw(&app, 50, 40);
    assert!(
        narrow.contains("Recent activity · 2"),
        "list stays:\n{narrow}"
    );
    assert!(
        !narrow.contains("CA$2,000.00"),
        "no clipped worth:\n{narrow}"
    );
}

/// Stealth is a screen, not a wallet: the money and the addresses stop
/// being printed, the rate in the title stays (it is public), and turning
/// it off puts everything back.
#[test]
fn stealth_hides_money_and_addresses() {
    let mut app = unlocked();
    app.view.fiat = Some("1 XMR ≈ $100.00".to_string());
    app.view.fiat_balance = Some("≈ $1,787.27".to_string());
    app.view.history[0].fiat = Some("$2,000.00".to_string());

    assert!(app.toggle_stealth().starts_with("stealth on"));
    let out = draw(&app, 100, 40);
    assert!(!out.contains("14.4831"), "balance hidden:\n{out}");
    assert!(out.contains("••••"), "something is masked:\n{out}");
    assert!(!out.contains("4AdUndXh"), "address hidden:\n{out}");
    assert!(!out.contains("≈ $1,787.27"), "balance worth hidden:\n{out}");
    assert!(!out.contains("$2,000.00"), "row worth hidden:\n{out}");
    // The quote is a rate, not a holding, so the title still says it.
    assert!(out.contains("1 XMR ≈ $100.00"), "rate stays:\n{out}");

    assert!(app.toggle_stealth().starts_with("stealth off"));
    let off = draw(&app, 100, 40);
    assert!(off.contains("14.4831"), "balance back:\n{off}");
    assert!(off.contains("4AdUndXh"), "address back:\n{off}");
}

/// With a rate known, the hero says what the balance is worth, under the
/// XMR figure rather than instead of it: the fiat number is a reading and
/// never the amount that will be sent.
#[test]
fn the_hero_prices_the_balance_when_a_rate_is_known() {
    let mut app = unlocked();
    let out = draw(&app, 100, 40);
    assert!(!out.contains("≈ $"), "no rate, no worth:\n{out}");

    app.view.fiat_balance = Some("≈ $1,787.27".to_string());
    let out = draw(&app, 100, 40);
    assert!(out.contains("14.4831 XMR"), "XMR stays:\n{out}");
    assert!(out.contains("≈ $1,787.27"), "worth below it:\n{out}");
    // The hero grew by a line, not the whole card: the title still ends
    // on the chain facts.
    assert!(
        out.lines().next().unwrap().contains("tip 2,845,102"),
        "chrome intact:\n{out}"
    );
}

/// The balance is one number, but the money sits on separate addresses:
/// the receive pane has to name them, and mark the part still locked.
#[test]
fn receive_pane_lists_what_each_address_holds() {
    let mut app = unlocked();
    app.set_pane(Pane::Receive);
    let out = draw(&app, 100, 40);
    assert!(out.contains("holdings"), "holdings heading:\n{out}");
    assert!(out.contains("sub 12"), "subaddress row:\n{out}");
    assert!(out.contains("2 XMR"), "its balance:\n{out}");
    assert!(out.contains("main"), "main row:\n{out}");
    assert!(out.contains("12.4831 XMR"), "main balance:\n{out}");

    // Everything on the main address: no subaddress row to invent.
    app.view.holdings = vec![AddressBalance {
        subaddress: None,
        amount: 2_000_000_000_000,
    }];
    let out = draw(&app, 100, 40);
    assert!(out.contains("holdings"), "heading stays:\n{out}");
    assert!(!out.contains("sub "), "no subaddress rows:\n{out}");

    // Nothing at all still says so instead of showing an empty box.
    app.view.holdings.clear();
    let out = draw(&app, 100, 40);
    assert!(
        out.contains("nothing on any address"),
        "empty state:\n{out}"
    );
}

/// An amount typed for the request belongs in the same QR the address is
/// in, so a payer's wallet fills the number in. It is a request, not a
/// holding: clearing it leaves the plain address behind, and stealth
/// masks it like every other amount.
#[test]
fn receive_pane_can_ask_for_an_amount() {
    let mut app = unlocked();
    app.set_pane(Pane::Receive);
    let out = draw(&app, 100, 40);
    assert!(!out.contains("request"), "no request yet:\n{out}");
    assert!(
        app.receive_request()
            .is_some_and(|u| u.starts_with("monero:") && !u.contains("tx_amount=")),
        "a bare address is still a payload"
    );

    // A real address is 95 characters, which is what sizes the request
    // QR: the short fixture would not prove the real payload fits.
    app.view.known = 1;
    app.view.issued = 1;
    app.receive_index = Some(1);
    app.view.receive_address =
        "42zWsfoYWfh2Fsd5td3WM6g7xJL8xrdiAhhHK6YMxv373gh4z3w936r3cABACqN5ctVyMHWGwv6sagoBjqie3KB386epyCY"
            .to_string();
    app.recv_amount = Some(250_000_000_000);
    let link = app.receive_request().expect("a link");
    assert!(
        link.ends_with("tx_amount=0.25"),
        "the amount rides in the URI: {link}"
    );
    let out = draw(&app, 120, 40);
    assert!(out.contains("request"), "the pane names it:\n{out}");
    assert!(out.contains("0.25 XMR"), "and the amount:\n{out}");
    assert!(
        out.contains("c copy link"),
        "copy says what it copies:\n{out}"
    );
    // A longer payload is a bigger QR, and one that no longer fits is
    // dropped silently — so the picture itself is what this checks.
    assert!(out.contains('█'), "the request QR still draws:\n{out}");

    // The ask is as revealing as a balance, so a shared screen hides it.
    app.stealth = true;
    let out = draw(&app, 100, 40);
    assert!(!out.contains("0.25 XMR"), "masked under stealth:\n{out}");
    assert!(out.contains(crate::tui::HIDDEN), "mask shown:\n{out}");

    app.stealth = false;
    app.recv_amount = None;
    let out = draw(&app, 100, 40);
    assert!(!out.contains("request"), "cleared:\n{out}");
    assert!(out.contains("c copy address"), "plain hint back:\n{out}");
}

/// `a` and `/request` open a card, not the command prompt: a field for
/// the amount, the address it is for, and the code it would produce —
/// updated as the number is typed, so the picture and the request cannot
/// disagree.
#[test]
fn the_request_card_has_a_field_and_previews_the_code() {
    let mut app = unlocked();
    app.open_request_card(Some("0.25"));
    let out = draw(&app, 120, 40);
    assert!(out.contains("request"), "card title:\n{out}");
    assert!(out.contains("amount"), "the field:\n{out}");
    assert!(out.contains("asks for"), "the live value row:\n{out}");
    assert!(out.contains("0.25 XMR"), "live value:\n{out}");
    // The address itself, not only its name: it is what the payer checks
    // against and what the code encodes.
    assert!(
        out.contains(&app.shown_address()[..16]),
        "the address is on the card:\n{out}"
    );
    assert!(out.contains("scan to pay"), "the code is labelled:\n{out}");
    assert!(out.contains("enter sets it"), "the keys:\n{out}");
    assert!(
        out.contains("esc cancels"),
        "the way out is not clipped:\n{out}"
    );
    assert!(
        out.contains("picks the address"),
        "the address key is not clipped:\n{out}"
    );
    assert!(out.contains('█'), "preview code:\n{out}");

    // Typing extends the preview rather than waiting for Enter.
    app.type_char('5');
    let out = draw(&app, 120, 40);
    assert!(out.contains("0.255 XMR"), "typed:\n{out}");

    // Empty is the clear, and it says so instead of drawing a code for
    // zero.
    app.request_card.as_mut().unwrap().amount.clear();
    let out = draw(&app, 120, 40);
    assert!(out.contains("empty clears the request"), "clear:\n{out}");
    assert!(!out.contains('█'), "no code for nothing:\n{out}");

    // A half-typed amount is neither a request nor an error yet.
    app.type_char('0');
    app.type_char('.');
    let out = draw(&app, 120, 40);
    assert!(out.contains("not an amount yet"), "half typed:\n{out}");

    // Fiat amounts convert live at the loaded quote (`10 us`, `10 cad`).
    app.view.xmr_price = Some(usd_price(100.0));
    app.request_card.as_mut().unwrap().amount = "10 us".to_string();
    let out = draw(&app, 120, 40);
    assert!(out.contains("0.1 XMR"), "10 us:\n{out}");
    assert!(out.contains('█'), "10 us QR:\n{out}");

    // Another currency shows fetching until its quote arrives, then converts.
    app.request_card.as_mut().unwrap().amount = "10 cad".to_string();
    let out = draw(&app, 120, 40);
    assert!(out.contains("fetching XMR/CAD"), "fetching cad:\n{out}");

    app.send_fiat_price = Some(xmrtui_core::price::Price {
        currency: "cad".to_string(),
        per_xmr: 200.0,
        at: 1_000,
    });
    let out = draw(&app, 120, 40);
    assert!(out.contains("0.05 XMR"), "10 cad:\n{out}");
    assert!(out.contains('█'), "10 cad QR:\n{out}");
}

/// A short window cannot hold a request QR: a real 95-character address
/// with an amount is a version-6 code, 21 rows even without its quiet
/// zone. Half a code would be a lie, so the pane says so and names what
/// still works, instead of going blank as if the picture had failed.
#[test]
fn a_short_window_says_why_the_qr_is_not_there() {
    let mut app = unlocked();
    app.set_pane(Pane::Receive);
    app.view.known = 1;
    app.view.issued = 1;
    app.receive_index = Some(1);
    // The fixture address is too short to size a real request code.
    app.view.receive_address =
        "42zWsfoYWfh2Fsd5td3WM6g7xJL8xrdiAhhHK6YMxv373gh4z3w936r3cABACqN5ctVyMHWGwv6sagoBjqie3KB386epyCY"
            .to_string();
    app.recv_amount = Some(250_000_000_000);
    let out = draw(&app, 120, 24);
    assert!(
        out.contains("no room for the QR here"),
        "explains the blank card:\n{out}"
    );
    assert!(
        out.contains("c copies the payment link"),
        "names the fallback:\n{out}"
    );
    assert!(!out.contains('█'), "no clipped code:\n{out}");
}

/// A 25-row window is a common full-screen terminal, and the pane's
/// card has 21 rows inside it — four short of the code with its quiet
/// zone. The code is still shown, trimmed, instead of being dropped.
#[test]
fn a_25_row_window_still_shows_the_code() {
    let mut app = unlocked();
    app.set_pane(Pane::Receive);
    app.view.known = 1;
    app.view.issued = 1;
    app.receive_index = Some(1);
    app.view.receive_address =
        "42zWsfoYWfh2Fsd5td3WM6g7xJL8xrdiAhhHK6YMxv373gh4z3w936r3cABACqN5ctVyMHWGwv6sagoBjqie3KB386epyCY"
            .to_string();
    app.recv_amount = Some(250_000_000_000);
    let out = draw(&app, 144, 25);
    assert!(out.contains('█'), "the pane's code fits:\n{out}");
    assert!(
        !out.contains("no room for the QR here"),
        "and is not refused:\n{out}"
    );

    // The card previews the same code, without waiting for Enter.
    app.open_request_card(Some("0.25"));
    let out = draw(&app, 144, 25);
    assert!(out.contains("asks for"), "the live amount:\n{out}");
    assert!(out.contains('█'), "the live code:\n{out}");
    assert!(!out.contains("no room for the QR"), "not refused:\n{out}");
}

/// A name decorates the index rather than replacing it: `sub 12 gifts`
/// still says which of the gift addresses a payment went to.
#[test]
fn a_subaddress_name_shows_beside_its_index() {
    let mut app = unlocked();
    app.set_pane(Pane::Receive);
    app.view.labels.insert((0, 12), "gifts".to_string());
    let out = draw(&app, 100, 40);
    assert!(out.contains("sub 12 gifts"), "named holdings row:\n{out}");

    // The address on offer carries the name too, so a payer can be told
    // which one it is without counting arrows.
    app.view.issued = 1;
    app.view.known = 1;
    app.view.receive_address = "8BqUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK".to_string();
    app.view.labels.insert((0, 1), "rent".to_string());
    let out = draw(&app, 100, 40);
    assert!(out.contains("sub 1 rent"), "named receive header:\n{out}");
}

/// A USD quote at `per_xmr`, for the swap's fiat suffix. The timestamp is
/// irrelevant to `xmr_value`, which prints no age marker.
fn usd_price(per_xmr: f64) -> xmrtui_core::price::Price {
    xmrtui_core::price::Price {
        currency: "usd".to_string(),
        per_xmr,
        at: 0,
    }
}

/// One live swap deposit: BTC in, XMR out.
fn a_trade() -> xmrtui_core::swap::Trade {
    xmrtui_core::swap::Trade {
        trade_id: "CG-ABC123".to_string(),
        rail: xmrtui_core::swap::Rail::CypherGoat,
        rate_mode: xmrtui_core::swap::RateMode::Floating,
        status: xmrtui_core::swap::TradeStatus::Waiting,
        deposit_addr: "bc1qexampledepositaddress00000000000000".to_string(),
        deposit_memo: String::new(),
        payout_addr: String::new(),
        amount_from: 0.01,
        amount_to: 0.5,
        provider: "Bitania".to_string(),
        ticker_from: "btc".to_string(),
        ticker_to: "xmr".to_string(),
    }
}

/// The swap form names the chain under the pair, and Enter on a side
/// opens a list where the chain is a column rather than something to
/// remember: `usdt` alone cannot say which network it moves on.
#[test]
fn the_swap_form_names_the_chain_and_lists_it_on_enter() {
    let mut app = unlocked();
    app.set_pane(Pane::Swap);
    app.swap.from = "btc".to_string();
    app.swap.to = "usdt".to_string();
    let out = draw(&app, 100, 30);
    assert!(out.contains("chain"), "the chain row:\n{out}");
    assert!(
        out.contains("BTC on Bitcoin") && out.contains("USDT on Tron"),
        "each side names its chain in caps, usdt defaulting to tron:\n{out}"
    );
    // The chain is a key/value row like the rest of the form, not a
    // free-standing line indented by eye: its label and value sit in the
    // same columns as the fields below it.
    let chain_line = out.lines().find(|l| l.contains("USDT on Tron")).unwrap();
    let amount_line = out.lines().find(|l| l.contains("sell amount")).unwrap();
    assert_eq!(
        chain_line.find("chain"),
        amount_line.find("sell amount"),
        "the chain label shares the label column:\n{out}"
    );
    // label column + the form's label width + its one space of gutter
    let label_at = chain_line.find("chain").unwrap();
    assert_eq!(
        chain_line.find("BTC on"),
        Some(label_at + crate::theme::LABEL_W as usize + 1),
        "the chain value starts where every field's value starts:\n{out}"
    );

    app.swap.to_net = "eth".to_string();
    let out = draw(&app, 100, 30);
    assert!(
        out.contains("USDT on Ethereum"),
        "a picked chain shows by name:\n{out}"
    );

    app.open_asset_picker(crate::tui::SwapSide::Buy);
    let out = draw(&app, 100, 30);
    assert!(out.contains("buy · asset and chain"), "the list:\n{out}");
    assert!(
        out.lines().any(|l| l.contains("USDT")
            && l.contains("Tether")
            && (l.contains("Tron") || l.contains("Ethereum"))),
        "a usdt row carries its ticker in caps and its chain by name:\n{out}"
    );
}

/// Only the XMR leg has a price: the app holds one XMR/fiat quote, so a
/// cross-rate between two other coins is left blank rather than guessed.
#[test]
fn the_swap_prices_its_xmr_leg() {
    let mut app = unlocked();
    app.set_pane(Pane::Swap);
    app.view.xmr_price = Some(usd_price(100.0));
    app.swap.from = "xmr".to_string();
    app.swap.to = "btc".to_string();
    app.swap.amount = "0.5".to_string();
    app.swap.rate = Some(xmrtui_core::swap::Rate {
        rail: xmrtui_core::swap::Rail::CypherGoat,
        rate_mode: xmrtui_core::swap::RateMode::Floating,
        trade_id: "est".to_string(),
        min_from: 0.0,
        amount_from: 0.5,
        amount_to: 0.0035,
        provider: "Bitania".to_string(),
        quotes: vec![xmrtui_core::swap::Quote {
            provider: "Bitania".to_string(),
            amount_to: 0.0035,
            kyc_level: 0,
        }],
    });
    let out = draw(&app, 120, 40);
    assert!(out.contains("≈ $50.00"), "what leaves is priced:\n{out}");

    // Buying XMR prices the payout: best line and every partner row.
    app.swap.from = "btc".to_string();
    app.swap.to = "xmr".to_string();
    app.swap.amount = "0.01".to_string();
    app.swap.rate = Some(xmrtui_core::swap::Rate {
        rail: xmrtui_core::swap::Rail::CypherGoat,
        rate_mode: xmrtui_core::swap::RateMode::Floating,
        trade_id: "est".to_string(),
        min_from: 0.0,
        amount_from: 0.01,
        amount_to: 0.2,
        provider: "Bitania".to_string(),
        quotes: vec![xmrtui_core::swap::Quote {
            provider: "Bitania".to_string(),
            amount_to: 0.2,
            kyc_level: 0,
        }],
    });
    let out = draw(&app, 120, 40);
    assert!(out.contains("0.2000 XMR"), "payout shown:\n{out}");
    assert!(
        out.matches("≈ $20.00").count() >= 2,
        "best and row are priced:\n{out}"
    );

    // Neither side is XMR: no rate can price this pair, so it says
    // nothing instead of inventing a cross-rate.
    app.swap.from = "btc".to_string();
    app.swap.to = "usdt".to_string();
    let out = draw(&app, 120, 40);
    assert!(!out.contains("≈ $"), "no guessed cross-rate:\n{out}");
}

/// A fiat amount in the sell field converts at the on-screen quote
/// when the coin being sold is XMR, previews as the XMR it becomes,
/// and is refused — with the reason named — when selling anything
/// else, or with no quote loaded.
#[test]
fn the_swap_takes_a_fiat_amount_when_selling_xmr() {
    let quote = usd_price(100.0);
    assert!(
        (crate::tui::App::parse_swap_amount("$50", true, Some(&quote)).unwrap() - 0.5).abs()
            < 1e-12
    );
    assert!(
        (crate::tui::App::parse_swap_amount("50 USD", true, Some(&quote)).unwrap() - 0.5).abs()
            < 1e-12
    );
    assert!(
        (crate::tui::App::parse_swap_amount("0.01", false, Some(&quote)).unwrap() - 0.01).abs()
            < 1e-12
    );
    let refused = crate::tui::App::parse_swap_amount("$50", false, Some(&quote)).unwrap_err();
    assert!(
        refused.contains("flip the pair"),
        "non-XMR sell names the fix: {refused}"
    );
    let no_quote = crate::tui::App::parse_swap_amount("$50", true, None).unwrap_err();
    assert!(
        no_quote.contains("no quote loaded"),
        "no quote names the fix: {no_quote}"
    );
    assert!(
        crate::tui::App::parse_swap_amount("€50", true, Some(&quote)).is_err(),
        "a foreign symbol is refused, never guessed"
    );
    assert_eq!(
        crate::tui::App::parse_swap_amount("", true, Some(&quote)).unwrap(),
        0.0
    );

    let mut app = unlocked();
    app.set_pane(Pane::Swap);
    app.view.xmr_price = Some(usd_price(100.0));
    app.swap.from = "xmr".to_string();
    app.swap.to = "btc".to_string();
    app.swap.amount = "$50".to_string();
    let out = draw(&app, 120, 40);
    assert!(
        out.contains("= 0.5 XMR"),
        "$50 previews as 0.5 XMR sold:\n{out}"
    );

    // Selling BTC for XMR without a cached BTC quote shows fetching status;
    // once cached, $50 converts cleanly to BTC units.
    app.swap.from = "btc".to_string();
    app.swap.to = "xmr".to_string();
    let out = draw(&app, 120, 40);
    assert!(
        out.contains("fetching BTC/USD price"),
        "shows fetching status before BTC quote arrives:\n{out}"
    );
    app.swap_sell_price = Some(("btc".to_string(), usd_price(50_000.0)));
    assert!(
        (crate::tui::App::parse_swap_amount_for(
            "10 usd",
            "btc",
            app.swap_sell_price.as_ref(),
            app.view.xmr_price.as_ref(),
        )
        .unwrap()
            - 0.0002)
            .abs()
            < 1e-9
    );
    // Any other supported fiat currency (e.g. `20 cad`) resolves using its own quote.
    let cad_quote = xmrtui_core::price::Price {
        currency: "cad".to_string(),
        per_xmr: 200.0,
        at: 1_700_000_000,
    };
    assert!(
        (crate::tui::App::parse_swap_amount_for(
            "20 cad",
            "xmr",
            Some(&("xmr".to_string(), cad_quote)),
            app.view.xmr_price.as_ref(),
        )
        .unwrap()
            - 0.1)
            .abs()
            < 1e-9
    );
    // USD stablecoins convert 1:1 immediately without a network quote.
    assert!(
        (crate::tui::App::parse_swap_amount_for("10 usd", "usdt", None, None).unwrap() - 10.0)
            .abs()
            < 1e-9
    );
}

/// An amount under the pair's minimum draws the number that would
/// pass, in the place the fiat reading would have gone: creating below
/// it is a refusal the service does not explain.
#[test]
fn a_below_minimum_amount_names_the_minimum() {
    let mut app = unlocked();
    app.set_pane(Pane::Swap);
    app.view.xmr_price = Some(usd_price(100.0));
    app.swap.from = "xmr".to_string();
    app.swap.to = "btc".to_string();
    app.swap.amount = "0.01".to_string();
    app.swap.rate = Some(xmrtui_core::swap::Rate {
        rail: xmrtui_core::swap::Rail::CypherGoat,
        rate_mode: xmrtui_core::swap::RateMode::Floating,
        trade_id: "est".to_string(),
        min_from: 0.01886,
        amount_from: 0.01,
        amount_to: 0.00006,
        provider: "Bitania".to_string(),
        quotes: vec![xmrtui_core::swap::Quote {
            provider: "Bitania".to_string(),
            amount_to: 0.00006,
            kyc_level: 0,
        }],
    });
    let out = draw(&app, 120, 40);
    assert!(
        out.contains("min 0.0189 XMR"),
        "the field says what would pass, not the fiat price:\n{out}"
    );
    assert!(
        !out.contains("≈ $1.00"),
        "the price yields to the minimum:\n{out}"
    );

    // At the minimum the warning is gone and the price is back.
    app.swap.amount = "0.02".to_string();
    let out = draw(&app, 120, 40);
    assert!(!out.contains("min 0.0189"), "no warning above it:\n{out}");
    assert!(out.contains("≈ $2.00"), "the price returns:\n{out}");
}

/// The deposit QR carries the chain's own URI and the trade shows both
/// sides, so a scanner fills in the amount and the person can check it.
#[test]
fn a_trade_deposit_draws_a_chain_aware_qr() {
    let mut app = unlocked();
    app.set_pane(Pane::Swap);
    app.swap.trade = Some(a_trade());
    let out = draw(&app, 120, 50);
    assert!(out.contains("send exactly"), "deposit line:\n{out}");
    assert!(out.contains("0.5 XMR"), "payout line:\n{out}");
    assert!(out.contains('█'), "the deposit QR draws:\n{out}");
    assert!(out.contains("c copy address"), "copy hint:\n{out}");

    // A window too narrow for text and code keeps the address, not half
    // a QR, and says why the code is missing.
    let narrow = draw(&app, 40, 30);
    assert!(
        narrow.contains("no room for the QR"),
        "a clipped code is refused:\n{narrow}"
    );

    // A 25-row terminal is the common full screen. A created swap makes
    // the deposit card the subject, so the form and the quote table give
    // their rows to it and the code still draws.
    let short = draw(&app, 144, 25);
    assert!(
        short.contains('█'),
        "the deposit QR draws at 25 rows:\n{short}"
    );
    assert!(
        !short.contains("no room for the QR"),
        "the code fits the whole card:\n{short}"
    );

    // A quote left over from before the trade is stale: it must not take
    // rows from the deposit card, and it must not bring the form back.
    app.swap.rate = Some(xmrtui_core::swap::Rate {
        rail: xmrtui_core::swap::Rail::CypherGoat,
        rate_mode: xmrtui_core::swap::RateMode::Floating,
        trade_id: "est".to_string(),
        min_from: 0.0,
        amount_from: 0.01,
        amount_to: 0.5,
        provider: "Bitania".to_string(),
        quotes: (0..6)
            .map(|i| xmrtui_core::swap::Quote {
                provider: format!("Partner {i}"),
                amount_to: 0.5,
                kyc_level: 0,
            })
            .collect(),
    });
    let cramped = draw(&app, 144, 25);
    assert!(
        cramped.contains("send exactly") && cramped.contains("bc1qexampledepositaddress"),
        "the deposit card keeps the payment rows:\n{cramped}"
    );
    assert!(
        cramped.contains("c copy address") && cramped.contains("tab edit"),
        "and the keys that act on it:\n{cramped}"
    );
    assert!(
        cramped.contains('█'),
        "the stale quote does not push the QR off the card:\n{cramped}"
    );
    assert!(
        !cramped.contains("kyc level") && !cramped.contains("best ·"),
        "the stale quote table is not drawn:\n{cramped}"
    );
    assert!(
        !cramped.contains("sell amount"),
        "the form waits for Tab:\n{cramped}"
    );
    // Tab is the way back to the form, and Esc puts the card back.
    let mut editing = unlocked();
    editing.set_pane(Pane::Swap);
    editing.swap.trade = Some(a_trade());
    editing.focus = Some(Focus::SwAmount);
    let with_form = draw(&editing, 144, 25);
    assert!(
        with_form.contains("sell amount"),
        "the form returns with focus:\n{with_form}"
    );
}

/// A just-created swap arrives as `NEW`, which used to be labelled
/// "quoted (not created)" right above the deposit address. It is an
/// instruction to pay now, and the exchange that holds the swap is named
/// beside it.
#[test]
fn a_new_trade_says_to_send_the_deposit() {
    let mut app = unlocked();
    app.set_pane(Pane::Swap);
    let mut trade = a_trade();
    trade.status = xmrtui_core::swap::TradeStatus::New;
    app.swap.trade = Some(trade);
    let out = draw(&app, 120, 50);
    assert!(
        out.contains("send the deposit"),
        "the label is an instruction, not a claim that nothing exists:\n{out}"
    );
    assert!(
        !out.contains("not created") && !out.contains("quoted"),
        "the old label is gone:\n{out}"
    );
    assert!(
        out.contains("via Bitania"),
        "the counterparty is on the card:\n{out}"
    );
    assert!(
        out.contains("send exactly"),
        "the payment rows stay:\n{out}"
    );
    assert!(out.contains('█'), "a live trade keeps its code:\n{out}");
}

/// A finished trade is a record, not a payment request: no deposit code
/// to scan, no "send exactly" for an address already paid, and the
/// amount that arrived is what remains.
#[test]
fn a_finished_trade_stops_asking_for_a_deposit() {
    let mut app = unlocked();
    app.set_pane(Pane::Swap);
    let mut trade = a_trade();
    trade.status = xmrtui_core::swap::TradeStatus::Finished;
    trade.payout_addr = "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa".to_string();
    app.swap.trade = Some(trade);
    let out = draw(&app, 120, 50);
    assert!(out.contains("✓ finished"), "the outcome is marked:\n{out}");
    assert!(
        !out.contains('█'),
        "a closed trade has no scannable deposit code:\n{out}"
    );
    assert!(
        !out.contains("send exactly"),
        "no instruction to pay a finished trade:\n{out}"
    );
    assert!(
        out.contains("received") && out.contains("0.5 XMR"),
        "what arrived is shown:\n{out}"
    );
    assert!(
        out.contains("bc1qexampledepositaddress"),
        "the deposit address stays for the record:\n{out}"
    );
    assert!(
        !out.contains("no room for the QR"),
        "a code is not missing, it is not wanted:\n{out}"
    );
    assert!(
        out.contains("enter re-quote"),
        "the next move is a quote:\n{out}"
    );
}

/// Failed, expired and refunded trades also lose the payment rows: their
/// deposit address must not be dressed up as somewhere to send money.
#[test]
fn a_failed_trade_drops_the_deposit_instruction() {
    let mut app = unlocked();
    app.set_pane(Pane::Swap);
    let mut trade = a_trade();
    trade.status = xmrtui_core::swap::TradeStatus::Failed;
    app.swap.trade = Some(trade);
    let out = draw(&app, 120, 50);
    assert!(out.contains("✗ failed"), "the outcome is marked:\n{out}");
    assert!(!out.contains('█'), "no code for a dead deposit:\n{out}");
    assert!(!out.contains("send exactly"), "nothing to send:\n{out}");
    assert!(!out.contains("received"), "nothing arrived:\n{out}");
}

/// A status refresh that failed used to be written to a message the
/// trade card never drew. It is visible now.
#[test]
fn a_failed_refresh_is_visible_over_the_trade() {
    let mut app = unlocked();
    app.set_pane(Pane::Swap);
    app.swap.trade = Some(a_trade());
    app.swap.message = "cyphergoat: HTTP 400".to_string();
    let out = draw(&app, 120, 50);
    assert!(
        out.contains("HTTP 400"),
        "the refresh error is on the card:\n{out}"
    );
    assert!(
        out.contains("● waiting for deposit"),
        "the status line stays above it:\n{out}"
    );
}

/// When the amount-carrying URI is too tall for the card, the deposit
/// address still gets a code: a scanner filling in the address is the
/// part that cannot be typed wrong.
#[test]
fn a_short_deposit_card_falls_back_to_the_address_qr() {
    let mut app = unlocked();
    app.set_pane(Pane::Swap);
    app.swap.trade = Some(a_trade());
    let out = draw(&app, 144, 20);
    assert!(out.contains('█'), "the fallback code draws:\n{out}");
    assert!(
        !out.contains("no room for the QR"),
        "a code that fits is not refused:\n{out}"
    );
}

/// Both swap lists answer the pointer: a click is the arrow keys plus
/// Enter, landing on the row under the cursor rather than whichever row
/// the keyboard had left highlighted.
#[test]
fn the_asset_and_receive_to_lists_are_clickable() {
    let mut app = unlocked();
    app.set_pane(Pane::Swap);
    app.open_asset_picker(crate::tui::SwapSide::Sell);
    draw(&app, 100, 30);
    let (x, y) = find_hit(&app, 100, 30, |h| h == Hit::Asset(3)).expect("a row");
    assert_eq!(app.click(x, y), Some(Click::Asset));
    assert_eq!(
        app.asset_picker.as_ref().map(|p| p.sel),
        Some(3),
        "the click moved the highlight to the row under it"
    );
    let (side, asset) = app.take_asset_picker().expect("a row was taken");
    assert_eq!(side, crate::tui::SwapSide::Sell);
    assert_eq!(app.swap.from, asset.ticker);
    assert_eq!(app.swap.from_net, asset.network);

    app.open_payout_picker();
    draw(&app, 100, 30);
    let (x, y) = find_hit(&app, 100, 30, |h| h == Hit::Payout(0)).expect("the main address");
    assert_eq!(app.click(x, y), Some(Click::Payout));
    assert_eq!(
        app.take_payout_picker(),
        Some(crate::tui::PayoutChoice::Address(None))
    );
}

/// Receive-to is a list of the wallet's own addresses ending in the row
/// that hands out another one, so a subaddress is reachable from the
/// form that pays it.
#[test]
fn the_receive_to_list_offers_a_new_subaddress() {
    let mut app = unlocked();
    app.set_pane(Pane::Swap);
    app.swap.to = "xmr".to_string();
    app.view.known = 2;
    app.receive_index = Some(1);
    app.open_payout_picker();
    let out = draw(&app, 100, 30);
    assert!(out.contains("receive to · own address"), "the list:\n{out}");
    assert!(out.contains("main address"), "main is a row:\n{out}");
    assert!(
        out.contains("+ new subaddress"),
        "and so is the new one:\n{out}"
    );
    assert!(
        out.contains("hands out 0/3"),
        "which one it will be:\n{out}"
    );
}

/// A bare `/fiat` is a question with fifty answers now, so the list opens
/// at the top, on the dollar — the row most visits are for, and the one
/// Enter's default should mean — while the currency actually in use is
/// marked with a dot instead of scrolled to. Each row shows the prefix
/// that will be printed: a code does not tell you which dollar sign.
#[test]
fn the_fiat_list_opens_on_the_dollar_and_marks_the_one_in_use() {
    let mut app = unlocked();
    app.open_fiat_picker(Some("chf"));
    let out = draw(&app, 100, 40);
    assert!(out.contains("fiat"), "card title:\n{out}");
    assert!(out.contains("CHF 1,234.56"), "the prefix it prints:\n{out}");
    assert!(out.contains("Canadian dollar"), "its neighbours:\n{out}");
    let first = out.lines().find(|l| l.contains("usd")).unwrap_or_default();
    assert!(
        first.contains("US dollar") && first.contains(crate::theme::SEL),
        "the dollar is the highlighted top row:\n{out}"
    );

    // Walking the list quotes nothing, so the row in use keeps saying so
    // after the arrow has left it.
    app.fiat_picker_move(1);
    let out = draw(&app, 100, 40);
    assert!(
        out.lines()
            .any(|l| l.contains("chf") && l.contains('•') && l.contains("🇨🇭")),
        "still the currency quoted:\n{out}"
    );
    app.fiat_picker_move(-1);
    assert_eq!(app.take_fiat_picker(), Some("usd"), "enter quotes the row");
}

/// Every currency in the picker has a flag, so the list is scannable
/// before the code is read.
#[test]
fn every_fiat_currency_has_a_flag() {
    for (code, _, _) in xmrtui_core::price::all() {
        assert!(crate::tui::fiat_flag(code).is_some(), "{code} has no flag");
    }
    let mut app = unlocked();
    app.open_fiat_picker(Some("usd"));
    let out = draw(&app, 100, 40);
    assert!(out.contains("🇺🇸"), "the dollar's flag:\n{out}");
    assert!(out.contains("🇪🇺"), "the euro's flag:\n{out}");
}

/// A fiat symbol carries its currency's colour, like an asset ticker in
/// the swap list, while the row around it stays readable body text.
#[test]
fn fiat_symbols_wear_their_currency_colour() {
    let mut app = unlocked();
    app.open_fiat_picker(Some("usd"));
    let mut term = Terminal::new(TestBackend::new(100, 40)).expect("terminal");
    term.draw(|f| app.draw(f)).expect("draw");
    let buf = term.backend().buffer();
    let area = buf.area();
    let (x, y) = (0..area.height)
        .flat_map(|y| (0..area.width).map(move |x| (x, y)))
        .find(|&(x, y)| buf[(x, y)].symbol() == "€")
        .expect("euro symbol is on its row");
    assert_eq!(
        buf[(x, y)].fg,
        crate::tui::fiat_color("eur").expect("euro has a colour")
    );
    // The row's name is not painted in the currency colour.
    let name_x = (x..area.width)
        .find(|&x| buf[(x, y)].symbol() == "e")
        .expect("name starts on the same row");
    assert_ne!(buf[(name_x, y)].fg, buf[(x, y)].fg);
}

/// A fiat symbol stays legible on every theme's card.
#[test]
fn every_fiat_colour_reaches_3_to_1_on_every_theme() {
    for palette in crate::theme::PALETTES {
        let Color::Rgb(cr, cg, cb) = palette.card else {
            continue;
        };
        for (code, _, _) in xmrtui_core::price::all() {
            let rgb = crate::tui::fiat_rgb(code).expect("fiat colour");
            let (r, g, b) = crate::tui::adapt_on(rgb, (cr, cg, cb));
            let ratio = crate::tui::contrast((r, g, b), (cr, cg, cb));
            assert!(ratio >= 3.0, "{code} on {}: {ratio:.2}:1", palette.name);
        }
    }
}

/// Fifty rows do not fit a card, so the list scrolls with the highlight.
#[test]
fn the_fiat_list_scrolls_with_the_highlight() {
    let mut app = unlocked();
    app.open_fiat_picker(Some("chf"));
    app.fiat_picker_goto(usize::MAX);
    let out = draw(&app, 100, 40);
    assert!(out.contains("Ukrainian hryvnia"), "last row:\n{out}");
    assert!(!out.contains("US dollar"), "scrolled past the top:\n{out}");
    assert!(out.contains("51/51"), "position in the list:\n{out}");
}

/// `p` is the point of the ordering: the currency someone keeps quoting
/// belongs under the dollar, marked, and stays there next session.
#[test]
fn a_pinned_currency_moves_under_the_dollar() {
    let mut app = unlocked();
    app.open_fiat_picker(Some("usd"));
    app.fiat_picker_goto(usize::MAX);
    assert_eq!(
        app.toggle_fiat_favorite(),
        Some(("uah", true)),
        "the highlighted row is pinned"
    );
    let out = draw(&app, 100, 40);
    let usd = out.find("US dollar").expect("the dollar stays on top");
    let uah = out.find("Ukrainian hryvnia").expect("the pin is on top");
    assert!(uah > usd, "pinned after the dollar:\n{out}");
    assert!(
        out.lines()
            .find(|l| l.contains("uah"))
            .is_some_and(|l| l.contains('★') && l.contains(crate::theme::SEL)),
        "marked and still highlighted, not left behind:\n{out}"
    );
    // And the row followed: Enter would quote the currency just pinned.
    assert_eq!(app.take_fiat_picker(), Some("uah"));

    // Unpinning puts it back where the table has it, still selected.
    app.open_fiat_picker(Some("uah"));
    app.fiat_picker_goto(1);
    assert_eq!(app.toggle_fiat_favorite(), Some(("uah", false)));
    assert!(app.fiat_favorites.is_empty());
    let out = draw(&app, 100, 40);
    assert!(!out.contains('★'), "no mark left behind:\n{out}");
    assert!(
        out.contains("Ukrainian hryvnia") && out.contains("51/51"),
        "still selected at the end of the table:\n{out}"
    );
}

/// Fifty rows is a scroll; three letters is a row. Typing narrows the
/// list by code, name or prefix, and Enter quotes the match without the
/// arrows ever being touched.
#[test]
fn typing_narrows_the_fiat_list_to_the_match() {
    let mut app = unlocked();
    app.open_fiat_picker(Some("usd"));
    for c in "canadian".chars() {
        app.fiat_picker_type(c);
    }
    let rows = app.fiat_rows();
    assert_eq!(rows.len(), 1, "one match: {rows:?}");
    assert_eq!(rows[0].0, "cad");
    let out = draw(&app, 100, 40);
    assert!(out.contains("filter"), "the field is on screen:\n{out}");
    assert!(out.contains("canadian"), "what was typed:\n{out}");
    assert!(!out.contains("US dollar"), "the rest is gone:\n{out}");

    // The first esc widens the list again rather than closing it.
    assert!(app.fiat_picker_escape(), "esc clears the filter");
    assert_eq!(app.fiat_rows().len(), 51);
    assert!(app.fiat_picker.is_some(), "still open");
    assert!(!app.fiat_picker_escape(), "a second esc closes it");
    app.cancel_fiat_picker();

    // Backspace erases one letter at a time, and the still-matching row
    // survives the widening.
    app.open_fiat_picker(Some("usd"));
    for c in "cad".chars() {
        app.fiat_picker_type(c);
    }
    app.fiat_picker_backspace();
    assert_eq!(app.fiat_query(), "ca");
    assert_eq!(app.fiat_rows()[0].0, "cad", "one letter is still a match");
    app.fiat_picker_type('d');
    assert_eq!(
        app.take_fiat_picker(),
        Some("cad"),
        "enter quotes the match"
    );
}

/// `s` reorders the same rows by code and keeps the highlight on the
/// currency it was on, so a sort is not a re-selection.
#[test]
fn the_fiat_list_sorts_by_code_and_keeps_the_highlight() {
    let mut app = unlocked();
    app.open_fiat_picker(Some("usd"));
    assert_eq!(
        app.fiat_rows()[0].0,
        "usd",
        "dollar first in the default order"
    );
    assert_eq!(app.toggle_fiat_sort(), Some(true));
    assert_eq!(app.fiat_rows()[0].0, "aed", "code A–Z");
    assert_eq!(app.take_fiat_picker(), Some("usd"), "still on the dollar");
    app.open_fiat_picker(Some("usd"));
    app.toggle_fiat_sort();
    let out = draw(&app, 100, 40);
    assert!(out.contains("sort a–z"), "the hint names the mode:\n{out}");
    let usd = out
        .lines()
        .find(|l| l.contains("US dollar"))
        .unwrap_or_default();
    assert!(
        usd.contains(crate::theme::SEL),
        "highlight followed the row:\n{out}"
    );
    assert_eq!(app.toggle_fiat_sort(), Some(false));
    assert_eq!(app.fiat_rows()[0].0, "usd", "back to the ordered list");
}

/// The sort and pin words in the hint are real buttons: a click lands on
/// the same action the key does.
#[test]
fn the_fiat_hint_buttons_are_clickable() {
    let mut app = unlocked();
    app.open_fiat_picker(Some("usd"));
    draw(&app, 100, 40);
    let (x, y) = find_hit(&app, 100, 40, |h| matches!(h, Hit::FiatSort)).expect("sort button");
    assert_eq!(app.click(x, y), Some(Click::FiatSort));
    // `click` returns the intent without toggling so `handle_mouse` ->
    // `sort_fiat` performs the single toggle instead of double-toggling.
    assert!(!app.fiat_alpha(), "click alone does not pre-toggle");
    assert_eq!(app.toggle_fiat_sort(), Some(true), "handler toggles once");
    draw(&app, 100, 40);
    let (x, y) = find_hit(&app, 100, 40, |h| matches!(h, Hit::FiatPin)).expect("pin button");
    assert_eq!(app.click(x, y), Some(Click::FiatPin));
}

/// `p` and `s` stay search letters only while the search can still use
/// them. Once the name is complete they act again, which is how the list
/// worked before it had a filter.
#[test]
fn fiat_keys_act_once_they_cannot_extend_the_search() {
    let mut app = unlocked();
    app.open_fiat_picker(Some("usd"));
    // `php` needs its last letter as much as its first.
    for c in "ph".chars() {
        app.fiat_picker_type(c);
    }
    assert!(!app.fiat_command_letter('p'), "php still matches");
    app.fiat_picker_type('p');
    assert_eq!(app.fiat_query(), "php");

    // A finished search hands `p` back to the pin.
    app.open_fiat_picker(Some("usd"));
    for c in "canadian".chars() {
        app.fiat_picker_type(c);
    }
    assert!(
        app.fiat_command_letter('p'),
        "no currency matches canadianp"
    );
    app.toggle_fiat_favorite();
    assert_eq!(
        app.fiat_query(),
        "canadian",
        "the p did not join the filter"
    );
    assert_eq!(app.fiat_favorites, vec!["cad"]);

    // The same for `s`, and the hint names the plain key once it works.
    app.open_fiat_picker(Some("usd"));
    for c in "swiss".chars() {
        app.fiat_picker_type(c);
    }
    assert!(app.fiat_command_letter('s'), "no currency matches swisss");
    let out = draw(&app, 100, 40);
    assert!(out.contains("p pin"), "plain p in the hint:\n{out}");
    assert!(out.contains("s sort"), "plain s in the hint:\n{out}");
    assert_eq!(app.toggle_fiat_sort(), Some(true));
    assert_eq!(app.fiat_query(), "swiss", "the s did not join the filter");
}

/// While the search can still grow, the hint names the chords: a hint
/// that said `p` would be telling people to type a letter.
#[test]
fn the_fiat_hint_names_the_chords_while_typing() {
    let mut app = unlocked();
    app.open_fiat_picker(Some("usd"));
    let out = draw(&app, 100, 40);
    assert!(
        out.contains("^p pin"),
        "chord before anything is typed:\n{out}"
    );
    assert!(
        out.contains("^s sort"),
        "chord before anything is typed:\n{out}"
    );
    assert!(
        out.contains("esc close"),
        "the whole hint fits the card:\n{out}"
    );
}

/// The bottom bar belongs to the list while it is open: the dashboard's
/// keys are not live there, so the bar names the picker's own.
#[test]
fn the_footer_names_the_fiat_keys_while_the_list_is_open() {
    let mut app = unlocked();
    app.open_fiat_picker(Some("usd"));
    let out = draw(&app, 100, 40);
    let footer = out.lines().last().unwrap_or_default();
    assert!(
        footer.contains("enter quote") && footer.contains("type filter"),
        "the filter is the first thing to name:\n{footer}"
    );
    assert!(
        !footer.contains("stealth") && !footer.contains("type /"),
        "no dashboard key is live under the card:\n{footer}"
    );

    // Once the search cannot take them, the plain letters show up here
    // too, the same way they do in the card's own hint.
    for c in "canadian".chars() {
        app.fiat_picker_type(c);
    }
    let out = draw(&app, 100, 40);
    let footer = out.lines().last().unwrap_or_default();
    assert!(
        footer.contains("p pin") && footer.contains("s sort"),
        "the keys that act are named:\n{footer}"
    );
}

/// The keys card names the backup key next to the copy keys, and a
/// backup's outcome is shown inside the card (the card sits over the
/// footer, so a toast there would be half hidden).
#[test]
fn the_keys_card_names_the_backup_key_and_shows_its_note() {
    let mut app = unlocked();
    app.keys_card = Some(crate::tui::KeysCard {
        address: "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQ2rS4tU6vW9xY".to_string(),
        view_hex: Zeroizing::new("ab".repeat(32)),
        spend_hex: Some(Zeroizing::new("cd".repeat(32))),
    });
    let out = draw(&app, 100, 40);
    assert!(
        out.contains("b backup") && out.contains("v copy view key"),
        "both keys fit the hint:\n{out}"
    );
    app.note(
        crate::theme::Severity::Info,
        "backed up the encrypted wallet · /tmp/w.xmrw",
    );
    let out = draw(&app, 100, 40);
    assert!(
        out.contains("backed up the encrypted wallet"),
        "the outcome shows in the card:\n{out}"
    );
}

/// A currency found by typing is pinned from its own row: the star in
/// front of it is a pin button, so the click does not quote the currency
/// or close the list the way clicking the row itself does.
#[test]
fn a_searched_currency_is_pinned_from_its_star() {
    let mut app = unlocked();
    app.open_fiat_picker(Some("usd"));
    for c in "canadian".chars() {
        app.fiat_picker_type(c);
    }
    let out = draw(&app, 100, 40);
    assert!(
        out.lines()
            .any(|l| l.contains(crate::theme::SEL) && l.contains("☆") && l.contains("cad")),
        "the star is on the searched row:\n{out}"
    );
    let (x, y) = find_hit(&app, 100, 40, |h| matches!(h, Hit::FiatStar(0))).expect("pin star");
    assert_eq!(app.click(x, y), Some(Click::FiatPin));
    // The click only names the action; the caller toggles and saves.
    assert_eq!(app.toggle_fiat_favorite(), Some(("cad", true)));
    assert!(app.fiat_picker.is_some(), "the list stays open");
    let out = draw(&app, 100, 40);
    assert!(
        out.lines()
            .any(|l| l.contains(crate::theme::SEL) && l.contains("★") && l.contains("cad")),
        "and now says pinned:\n{out}"
    );
}

/// A filter that matches nothing leaves the card up with the field still
/// editable, rather than dropping the modal and swallowing the keys.
#[test]
fn a_fiat_filter_with_no_match_keeps_the_list_open() {
    let mut app = unlocked();
    app.open_fiat_picker(Some("usd"));
    for c in "zzz".chars() {
        app.fiat_picker_type(c);
    }
    let out = draw(&app, 100, 40);
    assert!(out.contains("fiat"), "card still there:\n{out}");
    assert!(
        out.contains("no currency matches"),
        "says why it is empty:\n{out}"
    );
    assert!(app.fiat_picker.is_some());
    app.fiat_picker_backspace();
    app.fiat_picker_backspace();
    app.fiat_picker_backspace();
    assert_eq!(app.fiat_rows().len(), 51, "erasing brings them back");
}

/// The receive pane is where a hidden address matters most: the text and
/// the QR are both the address, and a camera pointed at the screen reads
/// the one that a person could not.
#[test]
fn stealth_hides_the_receive_address_and_qr() {
    let mut app = unlocked();
    app.set_pane(Pane::Receive);
    app.view.receive_address = app.view.address.clone();
    app.stealth = true;
    let out = draw(&app, 100, 40);
    assert!(!out.contains("4AdUndXh"), "address hidden:\n{out}");
    assert!(out.contains("hidden"), "the QR says so:\n{out}");
    assert!(!out.contains("12.4831 XMR"), "holdings hidden:\n{out}");
    // The labels stay: which address holds what is not the secret, how
    // much it holds is.
    assert!(out.contains("sub 12"), "labels stay:\n{out}");
}

/// A subaddress exists to be handed to one payer, so the receive pane has
/// to show that address, name which one it is, and keep the ones already
/// given out reachable.
#[test]
fn receive_pane_offers_the_subaddress_being_handed_out() {
    let mut app = unlocked();
    app.set_pane(Pane::Receive);
    let sub = "8BqUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQ2rS4tU6vW9xY";
    app.view.issued = 2;
    app.view.known = 2;
    app.view.receive_address = sub.to_string();

    // Newest by default: reopening the app must offer the address last
    // handed out, or the next payer is given the wrong one.
    let out = draw(&app, 100, 40);
    assert!(out.contains("sub 2"), "subaddress label:\n{out}");
    assert!(out.contains(&sub[..12]), "its address:\n{out}");
    assert!(
        !out.contains(&app.view.address[..12]),
        "not the main address:\n{out}"
    );
    assert!(out.contains("2 of 2 handed out"), "position:\n{out}");

    // Back to main, which is what `↑` a couple of times reaches.
    app.receive_index = Some(0);
    app.view.receive_address.clear();
    let out = draw(&app, 100, 40);
    assert!(out.contains("main"), "main label:\n{out}");
    assert!(
        out.contains(&app.view.address[..12]),
        "main address:\n{out}"
    );
    assert!(!out.contains(&sub[..12]), "no stale subaddress:\n{out}");
    assert!(
        out.contains("2 handed out — ↓ for the newest"),
        "says where the newest is:\n{out}"
    );

    // A wallet that has handed nothing out says how to start.
    app.view.issued = 0;
    app.view.known = 0;
    let out = draw(&app, 100, 40);
    assert!(out.contains("n hands out a subaddress"), "invite:\n{out}");
}

/// Switching the receive pane must not wait on the wallet lock: a scan
/// batch holds it while applying blocks, and `refresh_view` can only
/// `try_lock`. The label moved from the app state, but the address was
/// left on the previous one until the lock happened to be free.
#[test]
fn receive_pane_switches_addresses_while_the_wallet_is_busy() {
    use crate::{refresh_view, Shared};
    use std::sync::{Arc, Mutex};
    use xmrtui_core::wallet::{Keys, OpenWallet};

    let keys = Keys::generate_mnemonic().0;
    let mut wallet = OpenWallet::new(keys, monero_address::Network::Stagenet, 10);
    let (_, m1) = wallet.new_subaddress();
    let (_, m2) = wallet.new_subaddress();
    let main = wallet.address();
    let addr1 = wallet.address_for(Some((0, m1))).unwrap();
    let addr2 = wallet.address_for(Some((0, m2))).unwrap();
    let handle = Arc::new(tokio::sync::Mutex::new(wallet));
    let shared = Arc::new(Mutex::new(Shared::default()));
    shared.lock().unwrap().wallet = Some(handle.clone());

    let mut app = unlocked();
    app.set_pane(Pane::Receive);
    refresh_view(&shared, &mut app);
    let initial = draw(&app, 100, 40);
    assert!(
        initial.contains(&addr2[..12]),
        "starts on newest:\n{initial}"
    );

    // A scan batch is applying: the render pass cannot take the lock.
    let _busy = handle.try_lock().expect("wallet free before scan");
    app.nav(-1);
    refresh_view(&shared, &mut app);
    let out = draw(&app, 100, 40);
    assert!(
        out.contains(&addr1[..12]),
        "moved to sub 1 while busy:\n{out}"
    );
    assert!(!out.contains(&addr2[..12]), "newest must not stay:\n{out}");

    app.nav(-1);
    refresh_view(&shared, &mut app);
    let out = draw(&app, 100, 40);
    assert!(
        out.contains(&main[..12]),
        "moved to main while busy:\n{out}"
    );
    assert!(!out.contains(&addr1[..12]), "sub 1 must not stay:\n{out}");
}

/// Addresses that predate this app — a CLI wallet's, or ones paid before
/// the receive pane existed — are walkable and copyable, so an old
/// address can be handed out again instead of a new one minted beside it.
#[test]
fn receive_pane_reaches_addresses_that_predate_the_app() {
    use std::sync::{Arc, Mutex};
    use xmrtui_core::wallet::{EntryKind, HistoryEntry, Keys, OpenWallet};

    use crate::{refresh_view, Shared};

    let keys = Keys::generate_mnemonic().0;
    let mut wallet = OpenWallet::new(keys, monero_address::Network::Stagenet, 10);
    // A receipt tagged 0/3 with nothing handed out here: the chain knows
    // the address, this app never issued it.
    wallet.history.push(HistoryEntry {
        kind: EntryKind::In,
        height: 20,
        amount: 5,
        tx_hash: [9; 32],
        label: "received".to_string(),
        subaddress: Some((0, 3)),
        time: 0,
        fee: None,
        hex: None,
        note: None,
    });
    let shared = Arc::new(Mutex::new(Shared::default()));
    shared.lock().unwrap().wallet = Some(Arc::new(tokio::sync::Mutex::new(wallet)));

    let mut app = unlocked();
    app.set_pane(Pane::Receive);
    refresh_view(&shared, &mut app);
    assert_eq!(app.view.issued, 0, "nothing was handed out here");
    assert_eq!(app.view.known, 3, "but 0/3 exists on chain");
    assert_eq!(
        app.receive_label(),
        "sub 3",
        "newest first:\n{}",
        draw(&app, 100, 40)
    );
    let mut out = draw(&app, 100, 40);
    assert!(out.contains("3 of 3 addresses"), "{out}");

    // Walk down through the ones the chain knows to the main address.
    app.nav(-1);
    refresh_view(&shared, &mut app);
    assert_eq!(app.receive_label(), "sub 2");
    out = draw(&app, 100, 40);
    assert!(out.contains(&app.view.receive_address[..12]), "{out}");
    assert!(out.contains("2 of 3 addresses"), "{out}");
    // One step per press, so the main address is two more of them.
    for _ in 0..2 {
        app.nav(-1);
        refresh_view(&shared, &mut app);
    }
    assert_eq!(app.receive_label(), "main");
    assert_eq!(app.shown_address(), app.view.address);
}

/// A two-phase scan leaves a gap, so the balance may be missing an old
/// output: the screen has to say so and hold the send path back.
#[test]
fn provisional_balance_is_labelled_and_sends_are_held() {
    let mut app = unlocked();
    app.view.partial = true;
    app.view.phase = xmrtui_core::wallet::ScanPhase::Backfill;
    app.view.scan_pct = 37;
    let out = draw(&app, 100, 40);
    let title = out.lines().next().unwrap().to_string();
    assert!(
        title.contains("backfilling 37%"),
        "phase + progress:\n{title}"
    );
    assert!(!title.contains("synced"), "not synced yet:\n{title}");
    assert!(out.contains("balance provisional"), "labelled:\n{out}");

    app.set_pane(Pane::Send);
    let out = draw(&app, 100, 24);
    assert!(out.contains("still backfilling"), "send held:\n{out}");
}

/// A restore of the whole chain is a wait measured in hours: the screen
/// has to say how long, from the speed it actually measured.
#[test]
fn scan_shows_measured_speed_and_eta() {
    let mut app = unlocked();
    app.view.partial = true;
    app.view.phase = xmrtui_core::wallet::ScanPhase::Backfill;
    app.view.scan_pct = 20;
    app.view.rate = 120.0;
    app.view.eta = Some(Duration::from_secs(1_200));
    let out = draw(&app, 100, 30);
    let title = out.lines().next().unwrap().to_string();
    assert!(title.contains("eta 20m"), "title eta: {title:?}");
    assert!(title.contains("120 blk/s"), "title rate: {title:?}");
    assert!(title.contains("tip 2,845,102"), "tip survives: {title:?}");
    // The footer carries it too, so a notice expiring after six seconds
    // never takes the countdown with it.
    assert!(out.contains("120 blk/s  ·  eta 20m"), "footer:\n{out}");

    // Days are a real answer for a genesis backfill; they stay readable.
    app.view.rate = 6.0;
    app.view.eta = Some(Duration::from_secs(2 * 86_400 + 3_600));
    let out = draw(&app, 100, 30);
    assert!(out.contains("eta 2d 1h"), "long wait:\n{out}");
}

/// No measurement, no countdown: the first frames of a scan must not
/// invent one, and a caught-up wallet has nothing left to count down.
#[test]
fn no_eta_without_a_measurement_or_work_left() {
    let mut app = unlocked();
    app.view.partial = true;
    let out = draw(&app, 100, 30);
    assert!(!out.contains("eta "), "no invented eta:\n{out}");
    assert!(!out.contains("blk/s"), "no invented rate:\n{out}");
    // The first frames of a scan have no measurement, and that is not the
    // same thing as a scan that has stopped: only a measured zero says
    // `stalled`.
    assert!(
        !out.contains("stalled"),
        "unmeasured is not stalled:\n{out}"
    );
    app.view.rate_known = true;
    let out = draw(&app, 100, 30);
    assert!(
        out.contains("stalled"),
        "a measured scan that is not moving says so:\n{out}"
    );

    // Caught up (the cursor sits one past the tip block), with a stale
    // measurement still in the view.
    app.view.partial = false;
    app.view.scanned = app.view.tip + 1;
    app.view.rate = 120.0;
    app.view.eta = Some(Duration::from_secs(30));
    let out = draw(&app, 100, 30);
    assert!(!out.contains("eta "), "nothing left to wait for:\n{out}");
    assert!(!out.contains("blk/s"), "no speed when synced:\n{out}");
    assert!(out.contains("● synced"), "still says synced:\n{out}");
}

/// One frame's worth of ordering: `refresh_view` rebuilds the list from
/// the wallet and hands it to `order_history`, every frame.
fn resort(app: &mut App) {
    let mut rows = app.view.history.clone();
    app.order_history(&mut rows);
    app.view.history = rows;
}

/// The list is a view of a log, so its order is a preference. Clicking a
/// column header orders by it; clicking the column in use flips it.
#[test]
fn activity_headers_order_the_list_and_flip_direction() {
    let mut app = unlocked();
    // Default: newest first, which is what a list of payments is read for.
    resort(&mut app);
    assert_eq!(app.view.history[0].time, 1_700_000_000, "newest first");
    let newest = app.view.history[0].tx_hash.clone();

    let _ = draw(&app, 100, 40);
    let (x, y) = find_hit(&app, 100, 40, |h| h == Hit::HistorySort(HistSort::Amount))
        .expect("amount header is clickable");
    assert_eq!(app.click(x, y), None, "ordering needs no command");
    assert_eq!(app.hist_sort, HistSort::Amount);
    resort(&mut app);
    assert_eq!(app.view.history[0].amount, 2_000_000_000_000, "largest");

    // The same header again is the direction, not a different column.
    let _ = draw(&app, 100, 40);
    app.click(x, y);
    assert!(!app.hist_desc, "second click flips");
    resort(&mut app);
    assert_eq!(app.view.history[0].amount, 500_000_000_000, "smallest");
    // Re-sorting keeps the highlight on its own transaction rather than
    // on whatever row inherited the index.
    assert_eq!(
        app.view.history[app.hist_sel].tx_hash, newest,
        "selection follows its payment"
    );
    let out = draw(&app, 100, 40);
    assert!(
        out.contains("amount XMR↑"),
        "direction is on screen:\n{out}"
    );
}

/// Direction is a column too: `/sort direction` groups incoming and
/// outgoing, and the glyph header carries the arrow and is clickable.
#[test]
fn activity_can_be_ordered_by_direction() {
    let mut app = unlocked();
    // The arrow is on screen before the column is active, so the header
    // reads as a control without anyone having to find `/sort` first.
    let out = draw(&app, 100, 40);
    assert!(
        out.contains("±↕"),
        "direction column advertises its arrow:\n{out}"
    );
    let (x, y) = find_hit(&app, 100, 40, |h| {
        h == Hit::HistorySort(HistSort::Direction)
    })
    .expect("glyph header is clickable before it is active");
    assert_eq!(app.click(x, y), None);
    assert_eq!(app.hist_sort, HistSort::Direction);
    assert!(app.hist_desc, "first click on a new column is descending");

    assert_eq!(
        app.sort_cmd(Some(HistSort::from_arg("in/out").unwrap()), Some(false)),
        "activity order: direction ↑"
    );
    resort(&mut app);
    assert_eq!(app.view.history[0].kind, '+', "incoming first ascending");
    assert_eq!(app.view.history[1].kind, '-');

    app.sort_cmd(None, Some(true));
    resort(&mut app);
    assert_eq!(app.view.history[0].kind, '-', "outgoing first descending");
    let out = draw(&app, 100, 40);
    assert!(out.contains("±↓"), "arrow on the direction column:\n{out}");

    assert_eq!(app.click(x, y), None);
    assert_eq!(app.hist_sort, HistSort::Direction);
    assert!(!app.hist_desc, "clicking the column in use flips it");
}

/// The fiat column is a column like the others: clicking its header
/// orders the list, and the arrow lands on `fiat` rather than on
/// `amount`. The order is the same list — every row shares one rate —
/// but the person clicked that header, so that header is what answers.
#[test]
fn the_fiat_column_orders_the_list() {
    let mut app = unlocked();
    app.view.fiat = Some("1 XMR ≈ CA$100.00".to_string());
    app.view.history[0].fiat = Some("CA$2,000.00".to_string());
    app.view.history[1].fiat = Some("CA$500.00".to_string());
    let _ = draw(&app, 100, 40);
    let (x, y) = find_hit(&app, 100, 40, |h| h == Hit::HistorySort(HistSort::Fiat))
        .expect("fiat header is clickable");
    assert_eq!(app.click(x, y), None, "ordering needs no command");
    assert_eq!(app.hist_sort, HistSort::Fiat);
    resort(&mut app);
    assert_eq!(
        app.view.history[0].amount, 2_000_000_000_000,
        "largest worth"
    );
    let out = draw(&app, 100, 40);
    assert!(out.contains("fiat↓"), "arrow on the column clicked:\n{out}");
    assert!(!out.contains("amount XMR↓"), "not on amount:\n{out}");

    // `/sort fiat` is the same key from the prompt.
    assert_eq!(
        app.sort_cmd(Some(HistSort::from_arg("fiat").unwrap()), None),
        "activity order: fiat ↓"
    );
}

/// One click selects, the second opens — the same two steps the keyboard
/// takes, so a stray click cannot hide the list.
#[test]
fn clicking_an_activity_row_selects_then_opens_it() {
    let mut app = unlocked();
    let _ = draw(&app, 100, 40);
    let (x, y) = find_hit(&app, 100, 40, |h| h == Hit::HistoryRow(1)).expect("second row");
    assert_eq!(app.hist_sel, 0);
    assert_eq!(app.click(x, y), None);
    assert_eq!(app.hist_sel, 1, "click selects the row under the pointer");
    assert!(!app.show_tx, "one click only selects");
    let _ = draw(&app, 100, 40);
    app.click(x, y);
    assert!(app.show_tx, "clicking the selected row opens it");

    // The wheel is the same list, one step at a time.
    app.show_tx = false;
    app.wheel(true);
    assert_eq!(app.hist_sel, 0, "wheel up moves up the list");
    app.wheel(false);
    assert_eq!(app.hist_sel, 1);
}

/// A palette row is a button: clicking it runs that command, with no
/// trip through the prompt's highlight.
#[test]
fn clicking_a_palette_row_runs_that_command() {
    let mut app = unlocked();
    app.prompt = "/".to_string();
    let _ = draw(&app, 100, 40);
    let (x, y) = find_hit(&app, 100, 40, |h| h == Hit::Menu(1)).expect("second palette row");
    assert_eq!(app.click(x, y), Some(Click::Menu));
    assert_eq!(app.menu_sel, 1, "the clicked row is the one that will run");
}

#[test]
fn narrow_terminal_drops_the_tab_bar() {
    let app = unlocked();
    let out = draw(&app, 52, 20);
    // The form must never be clipped out of existence.
    assert!(
        out.contains("14.4831 XMR"),
        "balance survives narrow:\n{out}"
    );
    assert!(!out.contains("1 Balance"), "no tab bar:\n{out}");
    assert!(out.contains("type /"), "slash is the door:\n{out}");
}

#[test]
fn send_pane_validates_as_you_type() {
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    app.focus = Some(Focus::SAddr);
    // A real address, not a lookalike: the checksum is the point.
    let (keys, _) = xmrtui_core::wallet::Keys::generate_mnemonic();
    let real =
        xmrtui_core::wallet::OpenWallet::new(keys, monero_address::Network::Mainnet, 0).address();
    app.s_addr = real.clone();
    let good = draw(&app, 100, 24);
    assert!(good.contains("✓ valid"), "valid address:\n{good}");

    // One character changed: the checksum must catch it.
    let mut broken = real.clone();
    broken.replace_range(10..11, if &real[10..11] == "a" { "b" } else { "a" });
    app.s_addr = broken;
    let bad = draw(&app, 100, 24);
    assert!(
        bad.contains("✗ not a mainnet address"),
        "invalid address:\n{bad}"
    );

    // Focus moves to the amount, whose checks are independent.
    app.focus = Some(Focus::SAmount);
    app.s_amount = "abc".to_string();
    let amt = draw(&app, 100, 24);
    assert!(amt.contains("✗ not a number"), "bad amount:\n{amt}");

    app.s_amount = "9".to_string();
    let big = draw(&app, 100, 24);
    assert!(big.contains("✗ exceeds unlocked"), "over balance:\n{big}");
}

/// The review screen has to quote a fee, not the leftover of
/// `inputs − amount`: that leftover is change *and* fee, and showing it
/// as the fee is how a review lies about what the send costs. The quote
/// is the one the build reported, and the level it was built at travels
/// with it.
/// A send the wallet built knows what it paid and what it was. The
/// detail screen shows the fee only when it is known — an incoming
/// payment must not be labelled with a zero — and offers the raw bytes
/// to copy when they exist.
#[test]
fn tx_detail_shows_a_sends_fee_and_raw_bytes() {
    let mut app = unlocked();
    app.hist_sel = 1; // the outgoing entry
    app.show_tx = true;
    app.view.history[1].fee = Some(30_000_000);
    app.view.history[1].raw = Some("deadbeef".to_string());
    let out = draw(&app, 110, 26);
    assert!(out.contains("0.00003 XMR"), "fee row:\n{out}");
    assert!(out.contains("4 bytes"), "raw size:\n{out}");
    assert!(out.contains("c copy raw tx"), "copy affordance:\n{out}");

    // An incoming payment: no fee row, and `c` copies the hash.
    app.hist_sel = 0;
    let out = draw(&app, 110, 26);
    assert!(!out.contains("0.00003 XMR"), "no invented fee:\n{out}");
    assert!(out.contains("c copy hash"), "hash affordance:\n{out}");
}

/// A transaction's fiat worth comes from its block-time rate: the detail
/// shows it beside the amount, and a row with no price stays blank.
#[test]
fn tx_detail_shows_the_fiat_worth_at_the_block_time() {
    let mut app = unlocked();
    app.hist_sel = 0;
    app.show_tx = true;
    app.view.history[0].fiat = Some("CA$270.00".to_string());
    app.view.history[0].fiat_value = Some(270.0);
    let out = draw(&app, 110, 30);
    assert!(out.contains("CA$270.00"), "fiat row:\n{out}");
    assert!(out.contains("fiat"), "fiat label:\n{out}");

    app.view.history[0].fiat = None;
    app.view.history[0].fiat_value = None;
    let out = draw(&app, 110, 30);
    assert!(!out.contains("CA$270.00"), "no guessed worth:\n{out}");

    // The fiat column sorts by that worth, not by the XMR amount.
    app.hist_sort = HistSort::Fiat;
    app.hist_desc = true;
    let mut rows = app.view.history.clone();
    rows[0].fiat_value = Some(10.0);
    rows[1].fiat_value = Some(50.0);
    app.order_history(&mut rows);
    assert_eq!(rows[0].fiat_value, Some(50.0), "largest worth first");
}

/// The tx key belongs to a send this wallet built: the detail shows it,
/// offers `p`, and says nothing about a proof for a payment that
/// arrived here.
#[test]
fn tx_detail_shows_the_tx_key_of_a_send_this_wallet_built() {
    let mut app = unlocked();
    app.hist_sel = 1; // the outgoing entry
    app.show_tx = true;
    app.view.history[1].tx_key = Some("ab".repeat(32));
    let out = draw(&app, 110, 30);
    assert!(out.contains("tx key"), "a key heading:\n{out}");
    assert!(out.contains(&"ab".repeat(32)), "the key, in full:\n{out}");
    assert!(out.contains("p proof"), "the proof key is named:\n{out}");

    app.hist_sel = 0;
    let out = draw(&app, 110, 30);
    assert!(!out.contains("tx key"), "no key for incoming:\n{out}");
    assert!(!out.contains("p proof"), "no proof affordance:\n{out}");
}

/// A note is the person's prose, so it appears as written in the detail
/// view and does not stand in for the wallet's own label.
#[test]
fn tx_detail_shows_the_note_beside_the_label() {
    let mut app = unlocked();
    app.hist_sel = 0;
    app.show_tx = true;
    app.view.history[0].note = Some("rent for march".to_string());
    let out = draw(&app, 110, 26);
    assert!(out.contains("rent for march"), "note:\n{out}");
    assert!(out.contains("received"), "wallet label:\n{out}");
}

/// `/find` narrows the table, and the card says how many rows it is
/// hiding: a filtered list that looks like the whole history is how a
/// payment reads as lost.
#[test]
fn a_filter_narrows_the_table_and_counts_what_it_hides() {
    let mut app = unlocked();
    let rows = app.view.history.clone();
    app.hist_filter = Some("spent".to_string());
    app.set_history(rows);
    assert_eq!(app.view.history.len(), 1, "one outgoing row in the fixture");
    let out = draw(&app, 110, 26);
    assert!(out.contains("1 of 2"), "hidden rows are counted:\n{out}");
    assert!(out.contains("spent"), "the matching row:\n{out}");
    assert!(!out.contains("2,845,098"), "the other row is gone:\n{out}");
    // An empty result still explains itself and how to undo it.
    app.view.history.clear();
    let out = draw(&app, 110, 26);
    assert!(out.contains("esc clears the filter"), "empty state:\n{out}");
}

/// Ninety-five base58 characters are not compared by eye, so the send
/// pane shows both ends of the address once it parses — and only then.
#[test]
fn send_pane_shows_a_fingerprint_once_the_address_parses() {
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    app.focus = Some(Focus::SAddr);
    let (keys, _) = xmrtui_core::wallet::Keys::generate_mnemonic();
    let addr =
        xmrtui_core::wallet::OpenWallet::new(keys, monero_address::Network::Mainnet, 0).address();
    app.s_addr = addr.clone();
    let out = draw(&app, 100, 24);
    let fp = format!("{}…{}", &addr[..8], &addr[addr.len() - 8..]);
    assert!(out.contains(&fp), "fingerprint {fp}:\n{out}");
    assert!(out.contains("95 chars"), "length in characters:\n{out}");

    // A typo has no fingerprint: a verification line would lend the typo
    // the credibility it does not have.
    let mut broken = addr;
    broken.replace_range(10..11, if &broken[10..11] == "a" { "b" } else { "a" });
    app.s_addr = broken;
    let out = draw(&app, 100, 24);
    assert!(
        !out.contains("95 chars"),
        "no fingerprint for a typo:\n{out}"
    );
}

/// The coin list is the coin-control screen: one row per unspent output,
/// a frozen coin marked, a picked one ticked, and the two keys named
/// where they act.
#[test]
fn the_outputs_pane_marks_frozen_and_picked_coins() {
    let mut app = unlocked();
    app.view.outputs = vec![
        OutputRow {
            key_image: [1; 32],
            amount: 2_000_000_000_000,
            height: 3_000_100,
            subaddress: None,
            frozen: false,
            label: "savings".to_string(),
        },
        OutputRow {
            key_image: [2; 32],
            amount: 500_000_000_000,
            height: 2_999_000,
            subaddress: Some((0, 4)),
            frozen: true,
            label: String::new(),
        },
    ];
    app.view.frozen_balance = 500_000_000_000;
    app.out_picked.insert([1; 32]);
    app.set_pane(Pane::Outputs);
    let out = draw(&app, 110, 24);
    assert!(out.contains("outputs"), "its own title:\n{out}");
    assert!(out.contains("2 XMR"), "the picked coin:\n{out}");
    assert!(out.contains("0.5 XMR"), "the frozen coin:\n{out}");
    assert!(out.contains("sub 4"), "which address it sits on:\n{out}");
    assert!(out.contains("frozen"), "the state:\n{out}");
    assert!(out.contains("►"), "the picked row is highlighted:\n{out}");
    assert!(out.contains("1 output · 2 XMR"), "picked total:\n{out}");
    assert!(
        out.contains("0.5 XMR — kept out of automatic sends and sweeps"),
        "the frozen total says what freezing costs:\n{out}"
    );
    assert!(
        out.contains("f freeze/thaw") && out.contains("s pick for send"),
        "both keys are named:\n{out}"
    );
    assert!(
        out.contains("savings"),
        "a named coin shows its name:\n{out}"
    );
    assert!(
        out.contains("r name"),
        "naming a coin is named as a key:\n{out}"
    );
}

/// A failed quote has to stay visible on the send form: the footer
/// flash is only six seconds and a scan notice can overwrite it, which
/// is how pressing Enter on a send could look like it did nothing.
#[test]
fn a_failed_send_quote_stays_on_the_send_form() {
    use std::sync::{Arc, Mutex};

    let shared = Arc::new(Mutex::new(crate::Shared::default()));
    crate::send_failed(&shared, "cannot quote a fee: boom");
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    crate::refresh_view(&shared, &mut app);
    let (sev, note) = app.note_get().expect("error note");
    assert!(matches!(sev, crate::theme::Severity::Err));
    assert!(note.contains("cannot quote a fee: boom"), "{note}");
    let out = draw(&app, 100, 40);
    assert!(out.contains("cannot quote a fee: boom"), "{out}");

    // The shared slot was consumed, so a later refresh does not duplicate
    // or drop the note; it stays until the form changes or is retried.
    crate::refresh_view(&shared, &mut app);
    assert!(app.note_get().is_some());
}

#[test]
fn send_review_shows_the_quoted_fee_and_the_change_separately() {
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    app.s_addr = "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQrS4tU6vW9xY".to_string();
    app.s_amount = "0.5".to_string();
    app.send_confirm = Some(crate::tui::SendConfirm {
        request: vec![(app.s_addr.clone(), "0.5".to_string())],
        recipients: vec![(app.s_addr.clone(), 500_000_000_000)],
        total: 500_000_000_000,
        inputs_sum: 2_000_000_000_000,
        n_inputs: 2,
        fee: 30_000_000,
        change: 1_499_970_000_000,
        priority: xmrtui_core::wallet::FeeLevel::Elevated,
        sweep: false,
        sweep_tx: None,
        sweep_below: None,
        picked_inputs: 0,
        source: xmrtui_core::wallet::SendSource::Aggregate,
    });
    let out = draw(&app, 100, 24);
    assert!(out.contains("0.00003 XMR · elevated"), "quoted fee:\n{out}");
    assert!(out.contains("1.49997 XMR"), "change:\n{out}");
    assert!(
        out.contains("4AdUndXh…tU6vW9xY"),
        "both ends of the address, on the screen that spends it:\n{out}"
    );
    assert!(
        !out.contains("change + fee"),
        "the two must not be lumped:\n{out}"
    );
}

/// A batch is reviewed as a list: every recipient, the total, and one
/// fee for the transaction that pays them all.
#[test]
fn a_batch_review_lists_every_recipient_and_the_total() {
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    let addr =
        |i: usize| format!("4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQrS4tU6vW9x{i}");
    app.s_multi = true;
    app.s_rows = (1..=3)
        .map(|i| crate::tui::SendRow {
            addr: addr(i),
            amount: format!("{}", i),
        })
        .collect();
    app.s_row = 0;
    app.focus = Some(crate::tui::Focus::SAddr);
    let out = draw(&app, 110, 30);
    assert!(out.contains("3. to"), "every row is on screen:\n{out}");
    assert!(out.contains("3. amount"), "every row is on screen:\n{out}");
    assert!(out.contains("6 XMR"), "running total:\n{out}");

    app.send_confirm = Some(crate::tui::SendConfirm {
        request: app.send_request(),
        recipients: vec![
            (addr(1), 100_000_000_000),
            (addr(2), 200_000_000_000),
            (addr(3), 400_000_000_000),
        ],
        total: 700_000_000_000,
        inputs_sum: 900_000_000_000,
        n_inputs: 2,
        fee: 30_000_000,
        change: 199_970_000_000,
        priority: xmrtui_core::wallet::FeeLevel::Normal,
        sweep: false,
        sweep_tx: None,
        sweep_below: None,
        picked_inputs: 0,
        source: xmrtui_core::wallet::SendSource::Aggregate,
    });
    let out = draw(&app, 110, 32);
    assert!(out.contains("3 recipients"), "count:\n{out}");
    assert!(out.contains("0.7 XMR"), "total:\n{out}");
    assert!(out.contains("1. to"), "first recipient:\n{out}");
    assert!(out.contains("3. to"), "last recipient:\n{out}");
    assert!(out.contains("0.00003 XMR · normal"), "fee:\n{out}");
}

/// Opening the batch form leaves a blank row to type the next payee
/// into; it is not a recipient. A blank row with filled ones after it is
/// not skipped, because that would pay someone the form never showed.
#[test]
fn a_trailing_blank_row_is_not_a_recipient() {
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    app.s_addr = "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQrS4tU6vW9xY".to_string();
    app.s_amount = "0.5".to_string();
    app.open_multi_send();
    assert_eq!(app.s_rows.len(), 2, "a row to type into");
    assert_eq!(app.send_request().len(), 1, "the blank row is not a payee");

    app.s_rows[1].addr = "4AGJ".to_string();
    app.s_rows[1].amount = "1".to_string();
    assert_eq!(app.send_request().len(), 2);

    app.s_rows.push(crate::tui::SendRow::default());
    assert_eq!(app.send_request().len(), 2, "still two");
}

/// A sweep has no amount to show and no change to come back: the screen
/// has to say plainly that this empties the wallet, because that is the
/// one thing the person needs to understand before pressing enter.
#[test]
fn a_sweep_review_says_it_empties_the_wallet() {
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    let dest = "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQrS4tU6vW9xY".to_string();
    app.sweeping = true;
    app.s_addr = dest.clone();
    let out = draw(&app, 100, 24);
    assert!(
        out.contains("empties the wallet"),
        "the form says it:\n{out}"
    );
    assert!(!out.contains("amount"), "no amount field:\n{out}");

    app.send_confirm = Some(crate::tui::SendConfirm {
        request: app.send_request(),
        recipients: vec![(dest, 1_999_970_000_000)],
        total: 1_999_970_000_000,
        inputs_sum: 2_000_000_000_000,
        n_inputs: 3,
        fee: 30_000_000,
        change: 0,
        priority: xmrtui_core::wallet::FeeLevel::Normal,
        sweep: true,
        sweep_tx: None,
        sweep_below: None,
        picked_inputs: 0,
        source: xmrtui_core::wallet::SendSource::Aggregate,
    });
    let out = draw(&app, 100, 26);
    assert!(
        out.contains("Sweep — this empties the wallet"),
        "heading:\n{out}"
    );
    assert!(
        out.contains("1.99997 XMR"),
        "everything but the fee:\n{out}"
    );
    assert!(out.contains("nothing left"), "no change:\n{out}");
    assert!(out.contains("3 · 2 XMR"), "inputs:\n{out}");
}

/// A single-transaction sweep says which transaction is being spent and
/// does not claim the whole wallet is emptied.
#[test]
fn a_tx_sweep_review_names_the_transaction() {
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    let dest = "42zWsfoYWfh2Fsd5td3WM6g7xJL8xrdiAhhHK6YMxv373gh4z3w936r3cABACqN5ctVyMHWGwv6sagoBjqie3KB386epyCY".to_string();
    app.sweeping = true;
    app.s_addr = dest.clone();
    app.s_from = "3".to_string();
    app.sweep_tx = Some([0xab; 32]);
    let out = draw(&app, 100, 28);
    assert!(out.contains("outputs from tx"), "tx on form:\n{out}");
    assert!(out.contains("on sub 3"), "source on form:\n{out}");
    assert!(
        out.contains("sweeps one transaction's outputs"),
        "hint says what it spends:\n{out}"
    );

    app.send_confirm = Some(crate::tui::SendConfirm {
        request: app.send_request(),
        recipients: vec![(dest, 2_000_000_000_000)],
        total: 2_000_000_000_000,
        inputs_sum: 2_000_030_000_000,
        n_inputs: 2,
        fee: 30_000_000,
        change: 0,
        priority: xmrtui_core::wallet::FeeLevel::Normal,
        sweep: true,
        sweep_tx: Some(hex::encode([0xab; 32])),
        sweep_below: None,
        picked_inputs: 0,
        source: xmrtui_core::wallet::SendSource::Address(0, 3),
    });
    let out = draw(&app, 100, 28);
    assert!(
        out.contains("Sweep — this spends one transaction's outputs"),
        "heading:\n{out}"
    );
    assert!(
        out.contains("from") && out.contains("sub 3"),
        "source named:\n{out}"
    );
    assert!(
        out.contains("only that transaction's outputs are spent"),
        "no claim about the whole wallet:\n{out}"
    );
    assert!(
        !out.contains("the wallet is emptied"),
        "not a wallet-wide sweep:\n{out}"
    );
}

/// Sending from a subaddress names the source on the form and review,
/// validates a bad spec live, and keeps change on that same address.
#[test]
fn a_send_from_a_subaddress_shows_the_source_and_returns_change_there() {
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    let dest = "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQrS4tU6vW9xY".to_string();
    app.s_addr = dest.clone();
    app.s_amount = "0.5".to_string();
    app.s_from = "3".to_string();
    let out = draw(&app, 100, 28);
    assert!(out.contains("from"), "source field:\n{out}");
    assert!(out.contains("✓ sub 3"), "parsed source:\n{out}");

    app.s_from = "nope".to_string();
    let out = draw(&app, 100, 28);
    assert!(out.contains("bad source"), "bad source marked:\n{out}");
    assert!(
        out.contains("expected main, N or account/minor"),
        "the parse error is explained:\n{out}"
    );

    app.s_from = "3".to_string();
    app.send_confirm = Some(crate::tui::SendConfirm {
        request: app.send_request(),
        recipients: vec![(dest, 500_000_000_000)],
        total: 500_000_000_000,
        inputs_sum: 2_000_000_000_000,
        n_inputs: 1,
        fee: 30_000_000,
        change: 1_499_970_000_000,
        priority: xmrtui_core::wallet::FeeLevel::Normal,
        sweep: false,
        sweep_tx: None,
        sweep_below: None,
        picked_inputs: 0,
        source: xmrtui_core::wallet::SendSource::Address(0, 3),
    });
    let out = draw(&app, 100, 28);
    assert!(
        out.contains("sub 3") && out.contains("back to sub 3"),
        "review names source and change destination:\n{out}"
    );

    // A sweep from one address says which address it empties.
    app.send_confirm = None;
    app.sweeping = true;
    app.s_from = "main".to_string();
    let out = draw(&app, 100, 26);
    assert!(out.contains("empties main"), "sweep source:\n{out}");
    app.s_from = "3".to_string();
    let out = draw(&app, 100, 26);
    assert!(out.contains("empties sub 3"), "sweep subaddress:\n{out}");
}

/// The idle clock fires at the limit and nowhere before it; zero is off
/// rather than instant, because `/set lock 0` must mean never.
#[test]
fn idle_locks_at_the_limit_not_a_second_before() {
    let start = Instant::now();
    let limit = Duration::from_secs(300);
    assert!(!crate::tui::lock_due(start, start, limit));
    assert!(!crate::tui::lock_due(
        start,
        start + Duration::from_secs(299),
        limit
    ));
    assert!(crate::tui::lock_due(
        start,
        start + Duration::from_secs(300),
        limit
    ));
    assert!(crate::tui::lock_due(
        start,
        start + Duration::from_secs(9_999),
        limit
    ));
    assert!(!crate::tui::lock_due(
        start,
        start + Duration::from_secs(9_999),
        Duration::ZERO
    ));
}

/// A lock must leave nothing behind for whoever sits down next: no
/// address, no balance, no half-typed send, no quoted send, no log line
/// that named any of them — and it must ask for the same wallet's
/// password, not a name.
#[test]
fn lock_clears_secrets_and_asks_for_the_password() {
    let mut app = unlocked();
    app.s_addr = "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQrS4tU6vW9xY".into();
    app.s_amount = "0.5".into();
    app.open_multi_send();
    app.pane = Pane::Send;
    app.note(crate::theme::Severity::Info, "sent to 4AdUndXh…tU6vW9xY");
    assert!(!app.view.history.is_empty(), "fixture has history");

    app.lock(Some("zed".to_string()));

    assert!(!app.unlocked);
    assert!(app.view.history.is_empty());
    assert!(app.view.address.is_empty());
    assert_eq!(app.view.balance, 0);
    assert!(app.s_addr.is_empty() && app.s_amount.is_empty());
    assert!(!app.s_multi);
    assert_eq!(app.s_rows.len(), 1, "one empty row to type into");
    assert!(app.send_confirm.is_none() && app.send_prebuilt.is_none());
    assert!(app.receive_index.is_none());
    assert_eq!(app.u_name, "zed");
    assert_eq!(app.unlock_mode, crate::tui::UnlockMode::Open);
    assert_eq!(app.focus, Some(crate::tui::Focus::UPassword));
    let out = draw(&app, 100, 30);
    assert!(
        out.contains("open wallet"),
        "the form, not the welcome:\n{out}"
    );
    assert!(out.contains("zed"), "name prefilled:\n{out}");
    assert!(out.contains("password"), "password asked for:\n{out}");
    assert!(!out.contains("4AdUndXh"), "no address:\n{out}");
    assert!(!out.contains("14.4831 XMR"), "no balance:\n{out}");
}

/// Closing returns to the wallet list, not the same wallet's password
/// form: the secrets are scrubbed like a lock, but the shelf is what is
/// left on screen.
#[test]
fn close_returns_to_the_wallet_list() {
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    app.focus = Some(Focus::SAddr);
    app.s_addr = "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQ2rS4tU6vW9xY".into();
    app.prompt = "/cl".into();

    app.close_wallet(Some("zed".to_string()));

    assert!(!app.unlocked);
    assert!(!app.form_open, "the shelf, not the unlock form");
    assert!(app.focus.is_none());
    assert!(app.lock_pane.is_none());
    assert!(app.u_name.is_empty(), "no wallet prefilled");
    assert!(app.prompt.is_empty());
    assert!(app.view.history.is_empty());
    assert!(app.view.address.is_empty());
    assert!(app.s_addr.is_empty());
    let out = draw(&app, 100, 30);
    assert!(out.contains("your keys, your coins"), "welcome:\n{out}");
    assert!(!out.contains("open wallet"), "no unlock form:\n{out}");
    assert!(!out.contains("password"), "no password field:\n{out}");
    assert!(!out.contains("4AdUndXh"), "no address:\n{out}");
}

/// The `/password` card is the one place a file password is typed after
/// unlock, so it must paint asterisks rather than the words, and esc
/// must throw them away.
#[test]
fn password_card_masks_what_is_typed() {
    let mut app = unlocked();
    app.open_password_change();
    {
        let pw = app.pw_change.as_mut().expect("card open");
        *pw.current = "old-secret".to_string();
        *pw.new = "new-secret".to_string();
    }
    let out = draw(&app, 100, 30);
    assert!(out.contains("change password"), "title:\n{out}");
    assert!(out.contains("current") && out.contains("again"));
    assert!(!out.contains("old-secret"), "current masked:\n{out}");
    assert!(!out.contains("new-secret"), "new masked:\n{out}");
    assert!(out.contains("**********"), "10 dots for 10 chars:\n{out}");

    app.cancel_password_change();
    assert!(app.pw_change.is_none(), "esc drops the buffers");
    assert!(app.focus.is_none());
}

/// Before a review exists, the pane still says which priority the quote
/// will use — otherwise the setting is invisible until it is too late.
#[test]
fn send_pane_names_the_fee_priority_in_use() {
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    let out = draw(&app, 100, 24);
    assert!(out.contains("normal (/fee to change)"), "fee row:\n{out}");
    app.fee_level = xmrtui_core::wallet::FeeLevel::Priority;
    let out = draw(&app, 100, 24);
    assert!(out.contains("priority (/fee to change)"), "fee row:\n{out}");
}

#[test]
fn palette_only_opens_on_slash() {
    let app = unlocked();
    assert!(!app.menu_open(), "plain text opens nothing");
    let out = draw(&app, 100, 24);
    assert!(
        !out.contains("/send "),
        "no palette while typing nothing:\n{out}"
    );
}

#[test]
fn tx_detail_replaces_the_table() {
    let mut app = unlocked();
    app.show_tx = true;
    let out = draw(&app, 100, 24);
    assert!(out.contains("Transaction"), "detail heading:\n{out}");
    assert!(out.contains("incoming"), "direction:\n{out}");
    assert!(out.contains("confirmations"), "confirmations:\n{out}");
    // The block itself counts: 2,845,102 - 2,845,098 + 1.
    let confirmations = out
        .lines()
        .find(|l| l.contains("confirmations"))
        .unwrap_or_default();
    assert!(confirmations.contains('5'), "counted:\n{out}");
    assert!(out.contains("2,845,098"), "grouped height:\n{out}");
    assert!(
        out.contains(&local_long(1_700_000_000)),
        "block time:\n{out}"
    );
    // The full hash is the point of the detail view.
    assert!(out.contains("a1b2c3d4e5f6071829"), "full hash:\n{out}");
    assert!(out.contains("o opens the explorer"), "link hint:\n{out}");

    // No tip read: a count against a height nobody has is not zero
    // confirmations, it is an unknown.
    app.view.tip = 0;
    let out = draw(&app, 100, 24);
    let confirmations = out
        .lines()
        .find(|l| l.contains("confirmations"))
        .unwrap_or_default();
    assert!(confirmations.contains("unknown"), "no invented 0:\n{out}");
}

/// A subaddress the history fixture uses for the receive on row 0.
const SUB_ADDR: &str = "8Bk1nG4d3Yq2mR7vT9pW6xZ5cL8hF3jS4uA2eD7bN1kQ9wE5rT6yU3iO8pL2mK7vB4nH1sD5fG";

#[test]
fn history_rows_carry_a_date_and_name_their_address() {
    let mut app = unlocked();
    app.view.history[0].subaddress = Some((0, 12));
    let out = draw(&app, 120, 30);
    assert!(out.contains("date"), "date column:\n{out}");
    // The subaddress receipt: tagged, and dated from the block header.
    let row = out
        .lines()
        .find(|l| l.contains("sub 12"))
        .unwrap_or_else(|| panic!("subaddress row:\n{out}"));
    assert!(
        row.contains(&local_short(1_700_000_000)),
        "date on the row:\n{out}"
    );
    // A payment that arrived on the main address says `main`. Leaving it
    // blank made it look like an address that had never been recorded.
    let row = out
        .lines()
        .find(|l| l.contains("0.5"))
        .unwrap_or_else(|| panic!("main-address row:\n{out}"));
    assert!(row.contains("main"), "main is named:\n{out}");
    assert!(
        row.contains(&local_short(1_699_900_000)),
        "its date:\n{out}"
    );

    // A file with no times shows `unknown`, not 1970.
    app.view.history[1].time = 0;
    let out = draw(&app, 120, 30);
    assert!(out.contains("unknown"), "no invented epoch:\n{out}");
    assert!(!out.contains("01-01 00:00"), "never 1970:\n{out}");
}

#[test]
fn a_narrow_card_drops_the_hash_not_the_date() {
    // 80 columns squeezes the activity card. Truncating the date to
    // `11-14 22` is worse than losing the hash, which only confirms a row
    // the user has already selected.
    let app = unlocked();
    let out = draw(&app, 80, 24);
    assert!(
        out.contains(&local_short(1_700_000_000)),
        "date intact at 80 cols:\n{out}"
    );
    assert!(
        out.contains(&local_short(1_699_900_000)),
        "second date intact:\n{out}"
    );
    assert!(out.contains("main"), "address still named:\n{out}");
}

#[test]
fn block_time_maths_lands_on_the_right_day() {
    use xmrtui_core::time::utc_parts;
    assert_eq!(utc_parts(0), (1970, 1, 1, 0, 0));
    assert_eq!(utc_parts(1_700_000_000), (2023, 11, 14, 22, 13));
    // A leap day, which is where a naive 365-day year goes wrong.
    assert_eq!(utc_parts(1_709_164_800), (2024, 2, 29, 0, 0));
}

#[test]
fn activity_and_detail_name_the_subaddress() {
    let mut app = unlocked();
    app.view.history[0].subaddress = Some((0, 12));
    let out = draw(&app, 110, 30);
    assert!(out.contains("address"), "address column:\n{out}");
    assert!(out.contains("sub 12"), "tagged receive:\n{out}");

    app.view.selected_address = Some(SUB_ADDR.to_string());
    app.show_tx = true;
    let out = draw(&app, 110, 30);
    // An incoming payment: the wallet can name where it landed, and
    // nothing about who sent it — the chain does not carry that.
    assert!(out.contains("to"), "to row:\n{out}");
    assert!(out.contains("from"), "from row:\n{out}");
    assert!(out.contains("not on chain"), "sender is unknowable:\n{out}");
    assert!(out.contains("sub 12"), "detail value:\n{out}");
    // The whole address, in copyable pieces, not just the index.
    assert!(out.contains(&SUB_ADDR[..40]), "full address:\n{out}");

    // The other direction: a send names where the money left from.
    app.view.history[0].kind = '-';
    let out = draw(&app, 110, 30);
    assert!(out.contains("outgoing"), "direction flips:\n{out}");
    assert!(out.contains(&SUB_ADDR[..40]), "spent-from address:\n{out}");

    // A main-address payment has nothing to name, and does not print a
    // placeholder that would read as an index.
    app.view.history[0].subaddress = None;
    app.show_tx = false;
    let out = draw(&app, 110, 30);
    assert!(!out.contains("sub 12"), "no tag for main rows:\n{out}");
}

#[test]
fn welcome_is_a_dashboard_not_a_form() {
    let app = App::new();
    let wide = draw(&app, 100, 24);
    assert!(wide.contains("type /"), "welcome:\n{wide}");
    assert!(!wide.contains("password"), "no form until /create:\n{wide}");
    assert!(!wide.contains("1 create"), "no mode chips:\n{wide}");

    let mut form = App::new();
    form.form_open = true;
    let opened = draw(&form, 100, 24);
    assert!(opened.contains("password"), "form after /create:\n{opened}");
}

/// The lock screen is the shelf: the wallets that exist, with Enter on
/// the highlighted one asking for its password and nothing else.
#[test]
fn welcome_lists_wallets_and_enter_opens_one() {
    let mut app = App::new();
    app.wallet_files = vec!["amy".to_string(), "zed".to_string()];
    app.wallet_sel = 1;
    let out = draw(&app, 100, 30);
    assert!(out.contains("wallets"), "list heading:\n{out}");
    assert!(out.contains("amy") && out.contains("zed"), "files:\n{out}");
    assert!(out.contains("pick"), "hint names the keys:\n{out}");
    assert!(
        !out.contains("password"),
        "the list is not the form:\n{out}"
    );

    assert!(app.pick_wallet(), "enter opens the highlight");
    assert_eq!(app.u_name, "zed");
    assert_eq!(app.unlock_mode, crate::tui::UnlockMode::Open);
    assert_eq!(app.focus, Some(Focus::UPassword));
    let form = draw(&app, 100, 30);
    assert!(form.contains("password"), "then the password:\n{form}");
}

#[test]
fn a_create_form_notices_a_taken_name_before_the_password() {
    let mut app = App::new();
    app.wallet_files = vec!["main".to_string(), "savings".to_string()];
    app.unlock_mode = crate::tui::UnlockMode::Create;
    app.form_open = true;
    app.focus = Some(Focus::UName);
    app.u_name = "savings".to_string();
    assert!(
        app.unlock_name_taken(),
        "the name belongs to a file that exists"
    );

    // A new name is fine, and the same name in open mode is the point.
    app.u_name = "holiday".to_string();
    assert!(!app.unlock_name_taken());
    app.u_name = "savings".to_string();
    app.unlock_mode = crate::tui::UnlockMode::Open;
    assert!(!app.unlock_name_taken());

    // Trailing space in the field is not a second wallet.
    app.unlock_mode = crate::tui::UnlockMode::Restore;
    app.u_name = " savings ".to_string();
    assert!(app.unlock_name_taken());
}

#[test]
fn the_shelf_is_a_centered_block_not_a_left_edge_list() {
    let mut app = App::new();
    app.wallet_files = vec!["main".to_string(), "savings".to_string()];
    let out = draw(&app, 100, 30);
    let line = out
        .lines()
        .find(|l| l.contains("wallets"))
        .expect("the shelf is drawn");
    // Columns, not byte offsets: `►` is three bytes wide.
    let col = |l: &str, pat: &str| l[..l.find(pat).unwrap_or(0)].chars().count();
    let indent = col(line, "wallets");
    assert!(
        indent > 12,
        "the block sits under the centered mark, not at the card edge:\n{out}"
    );
    // Its names share the block's left edge, so the arrow column lines up.
    let name = out
        .lines()
        .find(|l| l.contains("main"))
        .expect("the file is listed");
    assert!(
        col(name, "main") == indent + 2,
        "names align with the heading's column:\n{out}"
    );
}

#[test]
fn welcome_with_no_wallets_still_points_at_slash() {
    let app = App::new();
    let out = draw(&app, 100, 24);
    assert!(
        out.contains("type / to create, restore or open"),
        "empty state:\n{out}"
    );
}

/// A broadcast send has no block yet, so the row says pending rather than
/// a date, and the detail view does not invent a confirmation count.
#[test]
fn a_payment_flashes_then_clears_and_rings_once() {
    let mut app = unlocked();
    app.on_paid(250_000_000_000, Instant::now());

    let (amount, _) = app.paid_flash().expect("the alert is running");
    assert_eq!(amount, 250_000_000_000);
    assert!(app.chime, "a payment plays a sound");
    let out = draw(&app, 110, 30);
    // Once in the hero, once in the footer: two places, because either
    // one alone is easy to miss.
    assert_eq!(
        out.matches("received").count(),
        2,
        "hero and footer:\n{out}"
    );
    assert!(out.contains("+0.25 XMR received"), "the amount:\n{out}");

    // A wallet left open must go back to its normal face.
    app.paid = Some((250_000_000_000, Instant::now() - Duration::from_secs(7)));
    assert!(app.paid_flash().is_none(), "the flash has a lifetime");
    // Only the transient footer keeps saying it; the hero is back to the
    // balance it always shows.
    let quiet = draw(&app, 110, 30);
    assert_eq!(
        quiet.matches("received").count(),
        1,
        "hero cleared:\n{quiet}"
    );
}

#[test]
fn a_muted_sound_leaves_the_flash_alone() {
    let mut app = unlocked();
    app.sound = false;
    app.on_paid(1, Instant::now());
    assert!(!app.chime, "/set sound off means no sound");
    assert!(app.paid_flash().is_some(), "the flash is not the sound");
    assert!(
        app.notify_paid.is_none(),
        "muted means no notification either"
    );
}

/// A payment queues exactly one desktop notification, carrying the
/// amount, and the event loop takes it once.
#[test]
fn a_payment_queues_one_notification() {
    let mut app = unlocked();
    app.on_paid(250_000_000_000, Instant::now());
    assert_eq!(app.notify_paid, Some(250_000_000_000));
    app.on_paid(1, Instant::now());
    assert_eq!(app.notify_paid, Some(1), "the newest payment wins the slot");
}

/// `$50` in the amount field previews as the XMR it converts to, and
/// with no quote loaded it is refused with the reason named.
#[test]
fn a_fiat_amount_previews_its_conversion() {
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    app.view.xmr_price = Some(usd_price(100.0));
    app.focus = Some(Focus::SAmount);
    app.s_amount = "$50".to_string();
    let out = draw(&app, 110, 30);
    assert!(
        out.contains("= 0.5 XMR"),
        "$50 at $100 previews:
{out}"
    );

    app.view.xmr_price = None;
    let out = draw(&app, 110, 30);
    assert!(
        out.contains("fetching XMR/USD") || out.contains("no quote"),
        "no quote says why:
{out}"
    );
    assert_eq!(
        crate::tui::App::parse_send_amount("$50", None).unwrap_err(),
        "fiat amount with no quote loaded — /fiat usd first, or type XMR"
    );
    assert_eq!(
        crate::tui::App::parse_send_amount("0.5", None).unwrap(),
        500_000_000_000
    );
}

#[test]
fn the_alert_points_at_the_newest_receive_and_lets_go() {
    let mut app = unlocked();
    let mut older = app.view.history[0].clone();
    older.kind = '+';
    older.tx_hash = "older".into();
    let mut newest = older.clone();
    newest.tx_hash = "newest".into();
    let rows = vec![older.clone(), newest.clone()];

    app.paid = Some((1, Instant::now()));
    app.note_paid_row(&rows);
    assert_eq!(app.paid_row.as_deref(), Some("newest"));

    // Longest-lived pointer: a re-sorted list must not repoint it.
    app.note_paid_row(&[older.clone()]);
    assert_eq!(app.paid_row.as_deref(), Some("newest"));

    // Once the flash is over the row goes back to being ordinary.
    app.paid = Some((1, Instant::now() - Duration::from_secs(7)));
    app.note_paid_row(&rows);
    assert!(app.paid_row.is_none());
}

#[test]
fn a_pending_send_reads_as_pending() {
    let mut app = unlocked();
    let mut row = app.view.history[0].clone();
    row.kind = '-';
    row.height = 0;
    row.time = 0;
    row.label = "sent to 4AdUndXh".to_string();
    app.view.history.insert(0, row);
    let out = draw(&app, 110, 30);
    assert!(out.contains("pending"), "row says pending:\n{out}");

    app.hist_sel = 0;
    app.show_tx = true;
    let detail = draw(&app, 110, 30);
    assert!(detail.contains("status"), "detail heading:\n{detail}");
    assert!(
        detail.contains("waiting for a block"),
        "no invented height:\n{detail}"
    );
    assert!(
        !detail.contains("confirmations"),
        "no confirmation count yet:\n{detail}"
    );
}

#[test]
fn open_picker_lists_files_and_empty_state() {
    let mut form = App::new();
    form.form_open = true;
    form.unlock_mode = crate::tui::UnlockMode::Open;
    form.wallet_files = vec!["amy".to_string(), "zed".to_string()];
    form.wallet_sel = 1;
    form.u_name = "zed".to_string();
    let out = draw(&form, 100, 30);
    assert!(out.contains("wallets · 2"), "picker heading:\n{out}");
    assert!(out.contains("amy") && out.contains("zed"), "files:\n{out}");
    assert!(out.contains("pick a file"), "hint:\n{out}");

    let mut empty = App::new();
    empty.form_open = true;
    empty.unlock_mode = crate::tui::UnlockMode::Open;
    let out = draw(&empty, 100, 30);
    assert!(out.contains("no wallet files yet"), "empty state:\n{out}");
}

/// The open form reads as one thing: the fields, then the shelf that
/// fills them, then a rule and the node the app is actually using. The
/// old order stranded the password between the list and the hints, and
/// the old row listed every node that could be dialled instead of the
/// one that is.
#[test]
fn the_open_form_puts_the_fields_above_the_shelf_and_names_its_node() {
    let mut app = App::new();
    app.form_open = true;
    app.unlock_mode = crate::tui::UnlockMode::Open;
    app.wallet_files = vec!["main".to_string()];
    let out = draw(&app, 100, 24);
    let password = out.find("password").expect("password field");
    let shelf = out.find("wallets · 1").expect("shelf");
    assert!(
        password < shelf,
        "password sits under the name, above the shelf:\n{out}"
    );
    assert!(
        out.contains("not connected · Mainnet"),
        "node state:\n{out}"
    );
    assert!(out.contains("/nodes"), "the list is a command away:\n{out}");

    // A dialled node: its label here, not the catalogue's first rows.
    let row = &xmrtui_core::nodes::for_network_idx(app.network_idx)[1];
    let (label, url) = (row.label, row.url());
    app.daemon.url = url;
    app.daemon.status = crate::daemon::ConnStatus::Ready;
    app.daemon.height = 3_819_352;
    let out = draw(&app, 100, 24);
    assert!(out.contains(label), "the node in use:\n{out}");
    assert!(out.contains("connected"), "its state:\n{out}");
}

/// The caret has to sit in the field being typed into. The form is
/// built at a placeholder origin and moved onto the card afterwards, and
/// that move once dragged the caret to the card's first row, so typing a
/// password walked the cursor across the network line.
#[test]
fn the_password_caret_stays_on_the_password_line() {
    let mut app = App::new();
    app.form_open = true;
    app.unlock_mode = crate::tui::UnlockMode::Open;
    app.wallet_files.clear();
    app.focus = Some(Focus::UPassword);
    app.u_password = Zeroizing::new("pw".to_string());
    let (text, at) = draw_with_cursor(&app, 100, 24);
    let at = at.expect("a caret in the focused field");
    let row = text.lines().nth(at.y as usize).expect("the caret's row");
    assert!(
        row.contains("password") && row.contains("**"),
        "caret sits on the password line, got {row:?}:\n{text}"
    );
    // One column past the mask: the caret is where the next `*` goes.
    let stars = row.find("**").expect("the mask");
    let col = row[..stars].chars().count() + 2;
    assert_eq!(at.x as usize, col, "caret follows the typed mask: {row:?}");
}

/// The node line is a door on both lock cards: the welcome card and the
/// open form open the list `/nodes` names, with one click.
#[test]
fn the_node_row_opens_the_list_from_either_lock_card() {
    let mut welcome = App::new();
    welcome.wallet_files = vec!["main".to_string()];
    draw(&welcome, 100, 24);
    let (x, y) = find_hit(&welcome, 100, 24, |h| h == Hit::NodeList).expect("welcome node row");
    assert_eq!(welcome.click(x, y), Some(Click::NodeList));

    let mut form = App::new();
    form.form_open = true;
    form.unlock_mode = crate::tui::UnlockMode::Open;
    form.wallet_files = vec!["main".to_string()];
    // Wide enough for the mark column, so the hit has to land on the row
    // the form was moved to, not where it was laid out.
    draw(&form, 144, 25);
    let (x, y) = find_hit(&form, 144, 25, |h| h == Hit::NodeList).expect("form node row");
    assert_eq!(form.click(x, y), Some(Click::NodeList));
    assert!(
        x < 94,
        "the hit stops at the form, not under the artwork: {x}"
    );

    // The welcome card says which node and how it is doing, not just that
    // one exists: "no daemon" lived only in the title before.
    let row = &xmrtui_core::nodes::for_network_idx(welcome.network_idx)[1];
    let label = row.label;
    welcome.daemon.url = row.url();
    welcome.daemon.status = crate::daemon::ConnStatus::Ready;
    welcome.daemon.height = 3_819_820;
    let out = draw(&welcome, 100, 24);
    assert!(out.contains(label), "the node in use:\n{out}");
    assert!(out.contains("connected"), "its state:\n{out}");
    assert!(out.contains("/nodes"), "the way to the list:\n{out}");
}

/// The node row carries the measured round trip — the dial's own timing
/// or the last `r` test — so a slow node is on screen before a wallet has
/// to live with it. A failed probe has no number to offer.
#[test]
fn the_node_line_shows_the_measured_latency() {
    let row = &xmrtui_core::nodes::for_network_idx(0)[1];
    let (label, url) = (row.label, row.url());

    let mut app = App::new();
    app.wallet_files = vec!["main".to_string()];
    app.daemon.url = url.clone();
    app.daemon.status = crate::daemon::ConnStatus::Ready;
    app.node_health = vec![crate::tui::NodeHealth {
        url: url.clone(),
        ms: 42,
        height: 3_819_820,
        error: String::new(),
    }];
    let out = draw(&app, 100, 24);
    assert!(out.contains("42ms"), "welcome line:\n{out}");
    assert!(out.contains(label), "with the node it timed:\n{out}");

    app.form_open = true;
    app.unlock_mode = crate::tui::UnlockMode::Open;
    let out = draw(&app, 144, 25);
    assert!(out.contains("42ms"), "open form row:\n{out}");

    // A second-long dial reads in seconds, the way the list shows it.
    app.node_health[0].ms = 2_400;
    let out = draw(&app, 100, 24);
    assert!(out.contains("2.4s"), "slow:\n{out}");

    // Nothing was measured for this node: no invented number.
    app.node_health[0].error = "refused".to_string();
    let out = draw(&app, 100, 24);
    assert!(!out.contains("ms") && !out.contains("2.4s"), "{out}");
}

#[test]
fn open_has_no_daemon_field_create_keeps_it() {
    // Skip the title row: "no daemon" there is the connection
    // state, not the form field this test is about.
    let body = |app: &App| {
        draw(app, 100, 30)
            .lines()
            .skip(1)
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut open = App::new();
    open.form_open = true;
    open.unlock_mode = crate::tui::UnlockMode::Open;
    let out = body(&open);
    assert!(!out.contains("daemon"), "no daemon in /open:\n{out}");

    let mut create = App::new();
    create.form_open = true;
    create.unlock_mode = crate::tui::UnlockMode::Create;
    let out = body(&create);
    assert!(out.contains("daemon"), "daemon stays in /create:\n{out}");
}

#[test]
fn debug_console_is_a_command_screen() {
    let mut app = App::new();
    app.set_pane(Pane::Debug);
    app.flash(crate::theme::Severity::Err, "connect: refused");
    let out = draw(&app, 100, 24);
    assert!(out.contains("debug"), "console heading:\n{out}");
    assert!(out.contains("connect: refused"), "log line:\n{out}");
    assert!(out.contains("locked"), "wallet state:\n{out}");
}

/// Not a test: a text screenshot, for eyeballing the design without a
/// terminal. Run with `cargo test shot -- --nocapture`.
#[test]
#[ignore]
fn shot() {
    let mut app = unlocked();
    println!("\n=== BALANCE (100x24) ===\n{}", draw(&app, 100, 24));
    app.on_paid(250_000_000_000, Instant::now());
    let rows = app.view.history.clone();
    app.note_paid_row(&rows);
    println!("\n=== PAID ===\n{}", draw(&app, 110, 34));
    app.paid = None;
    app.paid_row = None;
    app.show_tx = true;
    println!("\n=== TX DETAIL ===\n{}", draw(&app, 100, 24));
    app.show_tx = false;
    app.set_pane(Pane::Receive);
    println!("\n=== RECEIVE ===\n{}", draw(&app, 100, 24));
    app.set_pane(Pane::Swap);
    println!("\n=== SWAP ===\n{}", draw(&app, 100, 24));
    app.set_pane(Pane::Node);
    println!("\n=== NODE ===\n{}", draw(&app, 100, 24));
    app.node_net = Some(2);
    println!("\n=== NODE (testnet only) ===\n{}", draw(&app, 100, 24));
    app.node_net = None;
    app.set_pane(Pane::Local);
    app.local_running = true;
    app.local_tip = Some(1_250_000);
    app.local_up = Some(Duration::from_secs(3_725));
    app.daemon.height = 5_000_000;
    app.local_info = Some(xmrtui_core::local::LocalInfo {
        height: 1_250_000,
        target: 5_000_000,
        synced: false,
        busy: true,
        peers_out: 32,
        peers_in: 2,
        peers_reported: true,
        db_bytes: 64 * 1024 * 1024 * 1024,
        tx_pool: 12,
        version: "0.1.0-preview-release".to_string(),
        uptime: 0,
    });
    app.local_rate = 34.2;
    app.local_log = vec![
        "INFO net{zone=\"ClearNet\"}: Starting outbound connection maintainer".to_string(),
        "INFO Starting blockchain syncer".to_string(),
        "INFO Synchronised with the network".to_string(),
        "INFO incoming_block{height=3821500 txs=121}: Successfully added block".to_string(),
    ];
    println!("\n=== LOCAL ===\n{}", draw(&app, 100, 30));
    app.node_opts = Some(crate::tui::NodeOpts {
        rows: vec![
            xmrtui_core::local::Setting {
                key: "fast_sync".to_string(),
                value: "true".to_string(),
            },
            xmrtui_core::local::Setting {
                key: "offline".to_string(),
                value: "false".to_string(),
            },
            xmrtui_core::local::Setting {
                key: "p2p.clear_net.enable_inbound".to_string(),
                value: "true".to_string(),
            },
            xmrtui_core::local::Setting {
                key: "p2p.clear_net.max_inbound_connections".to_string(),
                value: "128".to_string(),
            },
            xmrtui_core::local::Setting {
                key: "p2p.clear_net.p2p_port".to_string(),
                value: "\"Default\"".to_string(),
            },
            xmrtui_core::local::Setting {
                key: "rpc.unrestricted.address".to_string(),
                value: "\"127.0.0.1\"".to_string(),
            },
            xmrtui_core::local::Setting {
                key: "rpc.unrestricted.enable".to_string(),
                value: "true".to_string(),
            },
            xmrtui_core::local::Setting {
                key: "storage.fjall_cache_size".to_string(),
                value: "\"Default\"".to_string(),
            },
        ],
        sel: 3,
        edit: None,
        error: None,
    });
    println!("\n=== LOCAL SETTINGS ===\n{}", draw(&app, 100, 30));
    app.node_opts = None;
    app.set_pane(Pane::Send);
    app.focus = Some(Focus::SAddr);
    let (keys, _) = xmrtui_core::wallet::Keys::generate_mnemonic();
    app.s_addr =
        xmrtui_core::wallet::OpenWallet::new(keys, monero_address::Network::Mainnet, 0).address();
    app.s_amount = "0.5".into();
    println!("\n=== SEND ===\n{}", draw(&app, 100, 24));
    app.show_help = true;
    println!("\n=== HELP ===\n{}", draw(&app, 100, 24));
    app.show_help = false;
    app.set_pane(Pane::Balance);
    app.prompt = "/sen".into();
    println!("\n=== PALETTE ===\n{}", draw(&app, 100, 24));
    let lock = App::new();
    println!("\n=== UNLOCK (100x24) ===\n{}", draw(&lock, 100, 24));
    println!("\n=== UNLOCK (56x20, no logo) ===\n{}", draw(&lock, 56, 20));
    // The shelf only exists once there are files, so the shot has some.
    let mut shelf = App::new();
    shelf.wallet_files = vec!["cold".into(), "main".into(), "savings".into()];
    shelf.wallet_sel = 1;
    println!("\n=== UNLOCK with wallets ===\n{}", draw(&shelf, 100, 24));
    let mut restore = App::new();
    restore.unlock_mode = crate::tui::UnlockMode::Restore;
    restore.u_seed = Zeroizing::new(
        "washing thirsty occur lectures tuesday fainted toxic adapt abnormal \
        memoir nylon mostly building shrugged online ember northern ruby woes dauntless boil \
        family illness inroads northern"
            .to_string(),
    );
    restore.focus = Some(Focus::USeed);
    println!(
        "\n=== RESTORE (100x24, long seed) ===\n{}",
        draw(&restore, 100, 24)
    );
}

#[test]
fn the_passphrase_field_only_appears_where_it_works() {
    // A build without CryptoNight cannot compute the offset, so offering
    // the field would produce a different wallet from the same words.
    // The label, not the hint: the hint says "passphrase" either way.
    fn has_field(out: &str) -> bool {
        out.lines()
            .any(|l| l.replace('│', "").trim_start().starts_with("passphrase"))
    }
    let want = cfg!(feature = "seed-passphrase");
    let mut app = App::new();
    app.form_open = true;
    let create = draw(&app, 100, 24);
    assert_eq!(has_field(&create), want, "create:\n{create}");
    app.unlock_mode = crate::tui::UnlockMode::Restore;
    let restore = draw(&app, 100, 24);
    assert_eq!(has_field(&restore), want, "restore:\n{restore}");
    // Open never asks for one: the file password is the only secret
    // between a locked wallet and its keys.
    app.unlock_mode = crate::tui::UnlockMode::Open;
    let open = draw(&app, 100, 24);
    assert!(!has_field(&open), "open:\n{open}");
}

/// Key routing: the same entry point the event loop uses, so a shortcut
/// that eats a keystroke a buffer needed shows up as a failing test
/// instead of as a mistyped address.
mod keys {
    use std::sync::{Arc, Mutex};

    use crossterm::event::{KeyCode, KeyModifiers};

    use super::*;
    use crate::tui::UnlockMode;
    use crate::{Ctx, Shared};

    /// No daemon, no wallet: enough for everything that does no I/O.
    fn ctx() -> Ctx {
        Ctx {
            rt: tokio::runtime::Runtime::new().expect("rt"),
            shared: Arc::new(Mutex::new(Shared::default())),
            stop: crate::Stop::new(),
            price_wake: Arc::new(tokio::sync::Notify::new()),
            local_on_open: std::sync::atomic::AtomicBool::new(false),
            local_off: false,
        }
    }

    fn press(ctx: &Ctx, app: &mut App, code: KeyCode) -> bool {
        crate::handle_key(ctx, app, code, KeyModifiers::NONE)
    }

    fn type_str(ctx: &Ctx, app: &mut App, s: &str) {
        for c in s.chars() {
            press(ctx, app, KeyCode::Char(c));
        }
    }

    #[test]
    fn slash_opens_the_form_digits_do_not() {
        let ctx = ctx();
        let mut app = App::new();
        press(&ctx, &mut app, KeyCode::Char('2'));
        assert!(!app.form_open, "a digit is not a command");
        assert_eq!(app.unlock_mode, UnlockMode::Create);
        press(&ctx, &mut app, KeyCode::Esc);
        type_str(&ctx, &mut app, "/create");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(app.form_open, "/create opens the form");
        assert_eq!(app.focus, Some(Focus::UName));
        press(&ctx, &mut app, KeyCode::Esc);
        assert!(!app.form_open, "esc returns to the dashboard");
    }

    #[test]
    fn open_picker_drives_the_name_field() {
        let ctx = ctx();
        let mut app = App::new();
        type_str(&ctx, &mut app, "/open");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(app.form_open);
        assert_eq!(app.unlock_mode, UnlockMode::Open);
        // Files come from the real wallet dir; the highlight owns the
        // arrows regardless of what is on disk.
        app.wallet_files = vec!["amy".to_string(), "zed".to_string()];
        app.wallet_sel = 0;
        app.u_name = "amy".to_string();
        app.focus = None;
        press(&ctx, &mut app, KeyCode::Down);
        assert_eq!(app.u_name, "zed", "highlight fills the name field");
        press(&ctx, &mut app, KeyCode::Up);
        assert_eq!(app.u_name, "amy");
        // An explicit name survives when no file matches it.
        press(&ctx, &mut app, KeyCode::Esc);
        type_str(&ctx, &mut app, "/open ghost");
        press(&ctx, &mut app, KeyCode::Enter);
        assert_eq!(app.u_name, "ghost");
    }

    #[test]
    fn open_switches_from_an_open_wallet() {
        let ctx = ctx();
        let mut app = unlocked();
        app.view.address =
            "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQrS4tU6vW9xY".to_string();
        app.pane = Pane::Send;
        app.focus = Some(Focus::SAddr);
        app.prompt = "/op".to_string();
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(!app.unlocked, "the open wallet is released first");
        assert!(app.form_open, "the picker replaces it");
        assert_eq!(app.unlock_mode, UnlockMode::Open);
        assert!(matches!(
            app.focus,
            Some(Focus::UName) | Some(Focus::UPassword)
        ));
        assert!(app.view.address.is_empty(), "secrets scrubbed");

        let mut app = unlocked();
        type_str(&ctx, &mut app, "/open savings");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(!app.unlocked);
        assert!(app.form_open);
        assert_eq!(app.unlock_mode, UnlockMode::Open);
        assert_eq!(app.u_name, "savings", "explicit name wins");
        assert!(matches!(
            app.focus,
            Some(Focus::UName) | Some(Focus::UPassword)
        ));
    }

    /// `esc` closes the unlock form, so `/` on an empty field is the
    /// only way to reach `/nodes` from the card. A field that already
    /// holds text keeps the character: a password may contain a slash.
    #[test]
    fn slash_reaches_the_palette_from_the_unlock_form() {
        let ctx = ctx();
        let mut app = App::new();
        type_str(&ctx, &mut app, "/open");
        press(&ctx, &mut app, KeyCode::Enter);
        // Whatever the wallet dir holds, start from an empty name.
        app.wallet_files.clear();
        app.wallet_sel = 0;
        app.u_name.clear();
        app.focus = Some(Focus::UName);
        type_str(&ctx, &mut app, "/nodes");
        assert_eq!(app.prompt, "/nodes", "the empty field gave up the slash");
        assert!(app.u_name.is_empty(), "nothing typed into the name");
        press(&ctx, &mut app, KeyCode::Enter);
        assert_eq!(app.lock_pane, Some(Pane::Node));

        let mut app = App::new();
        app.form_open = true;
        app.focus = Some(Focus::UPassword);
        type_str(&ctx, &mut app, "pw/");
        assert_eq!(
            app.u_password.as_str(),
            "pw/",
            "a slash after text is a character"
        );
        assert!(app.prompt.is_empty(), "no command started mid-password");
    }

    /// `/donate` shows the project's address with a code a phone can scan:
    /// a tip should not depend on typing 95 characters correctly. It works
    /// before a wallet is open, which is where a new user first looks.
    #[test]
    fn the_donate_card_shows_the_address_and_its_qr() {
        // A donation is only useful if the address is one a wallet accepts.
        assert!(
            xmrtui_core::wallet::addr_valid(
                monero_address::Network::Mainnet,
                crate::tui::DONATE_ADDRESS
            ),
            "the donation address does not parse on mainnet"
        );
        let ctx = ctx();
        let mut app = unlocked();
        app.open_donate_card(Some("0.05"));
        let out = draw(&app, 120, 30);
        assert!(out.contains("donate"), "card title:\n{out}");
        assert!(
            out.contains(crate::tui::DONATE_ALIAS),
            "the OpenAlias is shown:\n{out}"
        );
        assert!(out.contains("869qCzHT"), "the address is shown:\n{out}");
        assert!(out.contains("0.05"), "the amount is on the card:\n{out}");
        assert!(out.contains('█'), "a scannable code is drawn:\n{out}");
        assert!(
            out.contains("review the tip"),
            "says what enter does:\n{out}"
        );
        // The common 25-row window still gets a code: the quiet zone goes
        // before the code does.
        let out = draw(&app, 120, 25);
        assert!(out.contains('█'), "the code fits 25 rows:\n{out}");

        // Enter is a send, not a copy: the amount and the fixed address move
        // to the normal form, which is what quotes, signs and broadcasts.
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(app.donate_card.is_none(), "the card hands over");
        assert_eq!(app.pane, Pane::Send);
        assert_eq!(app.s_addr, crate::tui::DONATE_ADDRESS);
        assert_eq!(app.s_amount, "0.05");

        // Without an amount there is nothing to send, and the card stays up
        // rather than sending something nobody typed.
        app.open_donate_card(None);
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(app.donate_card.is_some(), "no amount, no tip");
        {
            let sh = ctx.shared.lock().unwrap();
            assert!(
                sh.notice.to_lowercase().contains("amount"),
                "says what is missing: {:?}",
                sh.notice
            );
        }

        // esc leaves without sending anything.
        press(&ctx, &mut app, KeyCode::Esc);
        assert!(app.donate_card.is_none(), "esc drops the card");

        // Fiat amounts convert live at the loaded quote and hand the typed
        // text to the normal send form, which quotes it before the review.
        app.view.xmr_price = Some(usd_price(100.0));
        app.open_donate_card(Some("10 us"));
        let out = draw(&app, 120, 30);
        assert!(out.contains("0.1 XMR"), "10 us:\n{out}");
        assert!(out.contains('█'), "10 us QR:\n{out}");
        assert!(out.contains("^c copy address"), "copy hint:\n{out}");

        app.open_donate_card(Some("10 cad"));
        let out = draw(&app, 120, 30);
        assert!(out.contains("fetching XMR/CAD"), "fetching cad:\n{out}");

        app.send_fiat_price = Some(xmrtui_core::price::Price {
            currency: "cad".to_string(),
            per_xmr: 200.0,
            at: 1_000,
        });
        let out = draw(&app, 120, 30);
        assert!(out.contains("0.05 XMR"), "10 cad:\n{out}");
        assert!(out.contains('█'), "10 cad QR:\n{out}");

        press(&ctx, &mut app, KeyCode::Enter);
        assert!(app.donate_card.is_none(), "the fiat tip hands over");
        assert_eq!(app.pane, Pane::Send);
        assert_eq!(app.s_addr, crate::tui::DONATE_ADDRESS);
        assert_eq!(app.s_amount, "10 cad");
    }

    /// `/seed` prints the wallet itself, so it asks for the file password
    /// first, and esc puts the words away without locking the session they
    /// were asked for in.
    #[test]
    fn the_seed_card_asks_for_the_password_and_shows_the_words() {
        let ctx = ctx();
        let mut app = unlocked();
        app.open_seed_card();
        type_str(&ctx, &mut app, "pw");
        let out = draw(&app, 100, 30);
        assert!(out.contains("seed backup"), "card title:\n{out}");
        assert!(out.contains("password"), "asks for it:\n{out}");
        assert!(out.contains("**"), "the password stays masked:\n{out}");
        assert!(!out.contains("word01"), "no words before it:\n{out}");

        let words = (1..=25)
            .map(|i| format!("word{i:02}"))
            .collect::<Vec<_>>()
            .join(" ");
        app.show_seed(Zeroizing::new(words));
        let out = draw(&app, 100, 30);
        for i in 1..=25 {
            assert!(out.contains(&format!("word{i:02}")), "word {i}:\n{out}");
        }
        assert!(
            !out.contains("**"),
            "the password buffer goes with it:\n{out}"
        );
        assert!(out.contains("c copies"), "says how to copy them:\n{out}");

        // Copying is the one shortcut the card keeps: it must not put the
        // words away, and the note must warn about where they went.
        press(&ctx, &mut app, KeyCode::Char('c'));
        {
            let sh = ctx.shared.lock().unwrap();
            assert!(
                sh.notice.contains("copied") && sh.notice.contains("clear the clipboard"),
                "copy confirmed: {:?}",
                sh.notice
            );
        }
        assert!(app.seed_words.is_some(), "a copy keeps the words up");
        assert!(app.seed_card.is_some(), "and the card open");

        press(&ctx, &mut app, KeyCode::Esc);
        assert!(app.seed_card.is_none(), "esc drops the card");
        assert!(app.seed_words.is_none(), "and the words with it");
        assert!(app.unlocked, "hiding the seed is not locking the wallet");
    }

    #[test]
    fn the_shelf_has_a_key_for_create_rename_and_delete() {
        let ctx = ctx();
        let mut app = App::new();
        app.wallet_files = vec!["main".to_string(), "old".to_string()];
        app.wallet_sel = 1;

        press(&ctx, &mut app, KeyCode::Char('c'));
        assert!(app.form_open, "c opens the create form");
        assert_eq!(app.unlock_mode, UnlockMode::Create);
        assert_eq!(app.focus, Some(Focus::UName));
        press(&ctx, &mut app, KeyCode::Esc);

        // The help card covers the shelf, so its letters wait until it is
        // closed rather than opening a form behind it.
        app.show_help = true;
        press(&ctx, &mut app, KeyCode::Char('c'));
        assert!(!app.form_open, "help owns the keys");
        app.show_help = false;

        // The highlight is the argument, so only the new name is typed,
        // then the password card confirms the rename.
        press(&ctx, &mut app, KeyCode::Char('r'));
        assert_eq!(app.prompt, "/rename old ");
        type_str(&ctx, &mut app, "savings");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(app.prompt.is_empty(), "the command ran");
        let card = app
            .wallet_file_card
            .as_ref()
            .expect("the rename card opens");
        assert_eq!(card.name, "old");
        assert!(
            matches!(&card.action, crate::tui::WalletFileAction::Rename { to } if to == "savings")
        );
        assert_eq!(app.focus, Some(Focus::WalletFilePassword));
        press(&ctx, &mut app, KeyCode::Esc);
        assert!(app.wallet_file_card.is_none(), "esc cancels the rename");

        // Delete points at the file and opens the password card; nothing
        // is removed without that wallet's file password.
        press(&ctx, &mut app, KeyCode::Char('d'));
        let card = app
            .wallet_file_card
            .as_ref()
            .expect("the delete card opens");
        assert_eq!(card.name, "old");
        assert!(matches!(card.action, crate::tui::WalletFileAction::Delete));
        assert_eq!(app.focus, Some(Focus::WalletFilePassword));
    }

    #[test]
    fn rm_asks_for_the_file_password_before_deleting() {
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        let ctx = ctx();
        let mut app = App::new();
        let name = format!(
            "xmrtui-rm-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let (keys, _) = xmrtui_core::wallet::Keys::generate_mnemonic();
        let mut ow =
            xmrtui_core::wallet::OpenWallet::new(keys, monero_address::Network::Mainnet, 0);
        let file = xmrtui_core::wallet::default_file(&name);
        ow.file = file.clone();
        ow.password = zeroize::Zeroizing::new("secret-pw".to_string());
        xmrtui_core::wallet::save(&ow).expect("save temp wallet");
        let _cleanup = Cleanup(file.clone());
        app.wallet_files = vec![name.clone()];

        type_str(&ctx, &mut app, &format!("/rm {name}"));
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(
            app.wallet_file_card.is_some(),
            "the card asks for the password"
        );
        assert!(file.exists(), "/rm alone does not delete the file");

        press(&ctx, &mut app, KeyCode::Enter);
        assert!(file.exists(), "an empty password does not delete");
        assert!(app.wallet_file_card.is_some(), "the card stays open");

        type_str(&ctx, &mut app, "wrong-pw");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(file.exists(), "a wrong password does not delete");
        assert!(app.wallet_file_card.is_some(), "the card stays open");
        let (_, note) = app.note_get().expect("a note says why");
        assert!(note.contains("password"), "{note}");

        for _ in 0.."wrong-pw".len() {
            press(&ctx, &mut app, KeyCode::Backspace);
        }
        type_str(&ctx, &mut app, "secret-pw");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(!file.exists(), "the file password deletes the file");
        assert!(
            app.wallet_file_card.is_none(),
            "the card closes after deletion"
        );
    }

    #[test]
    fn rename_asks_for_the_file_password_before_moving() {
        struct Cleanup(std::path::PathBuf, std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
                let _ = std::fs::remove_file(&self.1);
            }
        }

        let ctx = ctx();
        let mut app = App::new();
        let stamp = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let from = format!("xmrtui-rename-from-{stamp}");
        let to = format!("xmrtui-rename-to-{stamp}");
        let (keys, _) = xmrtui_core::wallet::Keys::generate_mnemonic();
        let mut ow =
            xmrtui_core::wallet::OpenWallet::new(keys, monero_address::Network::Mainnet, 0);
        let from_file = xmrtui_core::wallet::default_file(&from);
        let to_file = xmrtui_core::wallet::default_file(&to);
        ow.file = from_file.clone();
        ow.password = zeroize::Zeroizing::new("secret-pw".to_string());
        xmrtui_core::wallet::save(&ow).expect("save temp wallet");
        let _cleanup = Cleanup(from_file.clone(), to_file.clone());
        app.wallet_files = vec![from.clone()];

        type_str(&ctx, &mut app, &format!("/rename {from} {to}"));
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(
            app.wallet_file_card.is_some(),
            "the card asks for the password"
        );
        assert_eq!(app.focus, Some(Focus::WalletFilePassword));
        assert!(
            from_file.exists() && !to_file.exists(),
            "/rename alone does not move the file"
        );

        press(&ctx, &mut app, KeyCode::Enter);
        assert!(
            from_file.exists() && !to_file.exists(),
            "an empty password does not rename"
        );

        type_str(&ctx, &mut app, "wrong-pw");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(
            from_file.exists() && !to_file.exists(),
            "a wrong password does not rename"
        );
        assert!(app.wallet_file_card.is_some(), "the card stays open");

        for _ in 0.."wrong-pw".len() {
            press(&ctx, &mut app, KeyCode::Backspace);
        }
        type_str(&ctx, &mut app, "secret-pw");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(!from_file.exists(), "the old name is gone");
        assert!(to_file.exists(), "the new name holds the file");
        assert!(
            app.wallet_file_card.is_none(),
            "the card closes after the rename"
        );
        assert!(app.wallet_files.contains(&to));
        assert!(!app.wallet_files.contains(&from));
    }

    #[test]
    fn slash_debug_and_exit() {
        let ctx = ctx();
        let mut app = App::new();
        type_str(&ctx, &mut app, "/debug");
        press(&ctx, &mut app, KeyCode::Enter);
        assert_eq!(app.pane, Pane::Debug);
        app.flash(crate::theme::Severity::Err, "connect: refused");
        type_str(&ctx, &mut app, "clear");
        press(&ctx, &mut app, KeyCode::Enter);
        let out = super::draw(&app, 80, 24);
        assert!(
            !out.contains("connect: refused"),
            "clear empties the log:\n{out}"
        );
        type_str(&ctx, &mut app, "/exit");
        assert!(press(&ctx, &mut app, KeyCode::Enter), "/exit quits");
    }

    #[test]
    fn shortcuts_never_eat_keystrokes() {
        let ctx = ctx();
        let mut app = App::new();
        // A field is focused: every character must reach the buffer,
        // shortcut letters included.
        app.focus = Some(Focus::UName);
        type_str(&ctx, &mut app, "cool1c?");
        assert!(
            app.u_name.ends_with("cool1c?"),
            "every char reached the field: {:?}",
            app.u_name
        );

        // No field, but a command is being written: same rule.
        app.focus = None;
        type_str(&ctx, &mut app, "/copy");
        assert_eq!(app.prompt, "/copy");
        assert!(app.menu_open());
    }

    #[test]
    fn palette_opens_on_slash_and_picker_replaces_the_form() {
        let ctx = ctx();
        let mut app = App::new();
        type_str(&ctx, &mut app, "/node");
        assert!(app.menu_open());
        press(&ctx, &mut app, KeyCode::Enter);
        assert_eq!(app.lock_pane, Some(Pane::Node), "picker replaced the form");
        press(&ctx, &mut app, KeyCode::Esc);
        assert_eq!(app.lock_pane, None);
        assert!(!app.unlocked, "escaping never opens a wallet");
    }

    #[test]
    fn arrows_move_the_picker_locked_and_activity_once_open() {
        let ctx = ctx();
        let mut app = App::new();
        app.lock_pane = Some(Pane::Node);
        press(&ctx, &mut app, KeyCode::Down);
        press(&ctx, &mut app, KeyCode::Down);
        assert_eq!(app.node_sel, 2);
        press(&ctx, &mut app, KeyCode::Home);
        assert_eq!(app.node_sel, 0, "home slams to the first row");
        press(&ctx, &mut app, KeyCode::End);
        // Every network's curated remotes plus the local node row.
        let last = xmrtui_core::nodes::all(app.network_idx, None).count();
        assert_eq!(app.node_sel, last, "end slams to the last");

        let mut app = unlocked();
        app.unlocked = true;
        app.set_pane(Pane::Node);
        press(&ctx, &mut app, KeyCode::Down);
        press(&ctx, &mut app, KeyCode::Down);
        assert_eq!(app.node_sel, 2, "arrows move the node list after unlock");

        let mut app = unlocked();
        app.unlocked = true;
        press(&ctx, &mut app, KeyCode::Down);
        assert_eq!(app.hist_sel, 1);
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(app.show_tx, "enter opens the detail");
        press(&ctx, &mut app, KeyCode::Esc);
        assert!(!app.show_tx);
    }

    #[test]
    fn quit_is_listed_in_the_palette() {
        let ctx = ctx();
        let mut app = App::new();
        type_str(&ctx, &mut app, "/quit");
        assert!(
            app.menu_matches().iter().any(|m| m.name == "exit"),
            "typed /quit finds /exit"
        );
        let out = super::draw(&app, 120, 30);
        assert!(out.contains("/quit"), "alias shown in palette:\n{out}");
    }

    #[test]
    fn esc_backs_out_of_the_wallet_to_the_wallet_list() {
        let ctx = ctx();
        let mut app = unlocked();
        app.unlocked = true;
        // From a pane the first esc returns to the balance and the wallet
        // stays open.
        app.set_pane(Pane::Send);
        press(&ctx, &mut app, KeyCode::Esc);
        assert_eq!(app.pane, Pane::Balance);
        assert!(app.unlocked, "the first esc only leaves the pane");
        // With nothing left to unwind, esc closes the wallet to the shelf
        // instead of doing nothing.
        press(&ctx, &mut app, KeyCode::Esc);
        assert!(!app.unlocked, "esc closes the wallet");
        assert!(
            !app.form_open,
            "back on the wallet list, not the unlock form"
        );
        assert_eq!(app.unlock_mode, UnlockMode::Create);
    }

    #[test]
    fn help_toggles_and_escape_falls_back_to_balance() {
        let ctx = ctx();
        let mut app = unlocked();
        app.unlocked = true;
        app.set_pane(Pane::Swap);
        press(&ctx, &mut app, KeyCode::Char('?'));
        assert_eq!(app.prompt, "/", "? opens the slash palette");
        press(&ctx, &mut app, KeyCode::Esc);
        assert_eq!(app.pane, Pane::Balance);
    }

    #[test]
    fn seed_gate_swallows_everything_but_enter() {
        let ctx = ctx();
        let mut app = unlocked();
        app.unlocked = true;
        app.pending_backup = Some(Zeroizing::new("one two three".to_string()));
        press(&ctx, &mut app, KeyCode::Char('3'));
        assert_eq!(app.pane, Pane::Balance, "pane switch is blocked");
        assert_eq!(app.prompt, "", "keystrokes are swallowed");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(app.pending_backup.is_none(), "enter acknowledges");
    }

    #[test]
    fn backup_gate_copies_the_words_with_c() {
        let ctx = ctx();
        let mut app = unlocked();
        app.unlocked = true;
        app.pending_backup = Some(Zeroizing::new("one two three".to_string()));
        let out = draw(&app, 120, 30);
        assert!(out.contains("c copies"), "says how to copy them:\n{out}");
        press(&ctx, &mut app, KeyCode::Char('c'));
        {
            let sh = ctx.shared.lock().unwrap();
            assert!(
                sh.notice.contains("copied") && sh.notice.contains("clear the clipboard"),
                "copy confirmed: {:?}",
                sh.notice
            );
        }
        assert!(app.pending_backup.is_some(), "a copy keeps the gate up");
        assert!(
            app.clipboard_clear_at.is_some(),
            "copying seed arms event-loop clipboard clear"
        );
        assert_eq!(app.prompt, "", "and does not type into the prompt");
    }

    #[test]
    fn restore_paste_flattens_a_wrapped_seed() {
        let ctx = ctx();
        let mut app = App::new();
        type_str(&ctx, &mut app, "/restore");
        press(&ctx, &mut app, KeyCode::Enter);
        assert_eq!(app.focus, Some(Focus::USeed), "/restore focuses the seed");
        app.insert_text(
            "washing thirsty occur lectures tuesday\r\nfainted toxic adapt   abnormal\n",
        );
        assert_eq!(
            app.u_seed.as_str(),
            "washing thirsty occur lectures tuesday fainted toxic adapt abnormal",
            "newlines and runs of spaces collapse to one line"
        );
        assert_eq!(app.u_seed.split_whitespace().count(), 9);
        assert_eq!(app.prompt, "", "a paste never leaks into the prompt");
    }

    #[test]
    fn paste_without_a_focused_field_lands_in_the_prompt() {
        let mut app = App::new();
        app.insert_text("/debug\n");
        assert_eq!(app.prompt, "/debug", "trailing newline is not Enter");
        app.insert_text("   ");
        assert_eq!(app.prompt, "/debug", "blank paste is a no-op");
    }

    #[test]
    fn paste_cannot_type_through_the_seed_gate() {
        let mut app = App::new();
        app.focus = Some(Focus::UName);
        app.u_name.clear();
        app.pending_backup = Some(Zeroizing::new("one two three".to_string()));
        app.insert_text("hunter2");
        assert_eq!(app.u_name, "", "the gate swallows paste too");
    }

    #[test]
    fn node_picker_uses_the_highlight_not_a_default() {
        let mut app = App::new();
        assert!(
            app.node_url.is_empty(),
            "no default to shadow the list: {:?}",
            app.node_url
        );
        // Highlighted pick wins when the custom field is untouched.
        app.lock_pane = Some(Pane::Node);
        app.node_sel = 1;
        app.focus = None;
        let want = xmrtui_core::nodes::for_network_idx(app.network_idx)[1].url();
        assert_eq!(crate::pick_node(&app), Some((app.network_idx, want)));
        // A stale custom value with no focus must not shadow the pick.
        // This was the localhost bug: every pick dialled 127.0.0.1.
        app.node_url = "http://127.0.0.1:18081".to_string();
        app.focus = None;
        let want = xmrtui_core::nodes::for_network_idx(app.network_idx)[1].url();
        assert_eq!(crate::pick_node(&app), Some((app.network_idx, want)));
        // Focused custom field with text wins, and it is a URL for the
        // network the app is on, not for whatever the list happens to
        // show further down.
        app.focus = Some(Focus::NodeUrl);
        assert_eq!(
            crate::pick_node(&app),
            Some((app.network_idx, "http://127.0.0.1:18081".to_string()))
        );
        // Focused but empty falls back to the list.
        app.node_url.clear();
        let want = xmrtui_core::nodes::for_network_idx(app.network_idx)[1].url();
        assert_eq!(crate::pick_node(&app), Some((app.network_idx, want)));
    }

    #[test]
    fn add_node_opens_from_both_node_panes_and_cycles_fields() {
        let ctx = ctx();

        let mut app = App::new();
        app.lock_pane = Some(Pane::Node);
        press(&ctx, &mut app, KeyCode::Char('a'));
        assert!(app.add_node.is_some(), "a opens the card while locked");
        assert_eq!(app.focus, Some(Focus::AddNodeUrl));
        // The card owns the keyboard: q types into the host instead of quitting.
        assert!(!press(&ctx, &mut app, KeyCode::Char('q')));
        assert_eq!(app.add_node.as_ref().unwrap().url, "q");
        press(&ctx, &mut app, KeyCode::Tab);
        assert_eq!(app.focus, Some(Focus::AddNodeUser));
        press(&ctx, &mut app, KeyCode::Tab);
        assert_eq!(app.focus, Some(Focus::AddNodePass));
        press(&ctx, &mut app, KeyCode::Tab);
        assert_eq!(app.focus, Some(Focus::AddNodeUrl));
        press(&ctx, &mut app, KeyCode::BackTab);
        assert_eq!(app.focus, Some(Focus::AddNodePass));
        press(&ctx, &mut app, KeyCode::Esc);
        assert!(app.add_node.is_none(), "esc closes the card");
        assert_eq!(app.lock_pane, Some(Pane::Node), "the node list stays");
        assert_eq!(app.focus, None);
        let out = draw(&app, 100, 30);
        assert!(
            out.contains("a add"),
            "locked footer advertises add:
{out}"
        );

        let mut app = unlocked();
        app.set_pane(Pane::Node);
        press(&ctx, &mut app, KeyCode::Char('a'));
        assert!(app.add_node.is_some(), "a opens the card on the open pane");
        press(&ctx, &mut app, KeyCode::Esc);
        assert!(app.add_node.is_none());
        assert_eq!(app.pane, Pane::Node);
    }

    #[test]
    fn add_node_card_shows_the_optional_login_and_masks_the_password() {
        let mut app = unlocked();
        app.set_pane(Pane::Node);
        app.open_add_node();
        {
            let card = app.add_node.as_mut().expect("card open");
            card.url = "https://node.example:18089".to_string();
            card.user = "alice".to_string();
            card.password = Zeroizing::new("s3cret".to_string());
        }
        let out = draw(&app, 100, 30);
        assert!(out.contains("add node"), "title:\n{out}");
        assert!(out.contains("host / url"), "host label:\n{out}");
        assert!(out.contains("username"), "username label:\n{out}");
        assert!(out.contains("password"), "password label:\n{out}");
        assert!(out.contains("https://node.example:18089"), "host:\n{out}");
        assert!(out.contains("alice"), "username:\n{out}");
        assert!(!out.contains("s3cret"), "password masked:\n{out}");
        assert!(out.contains("******"), "six mask chars:\n{out}");
        assert!(
            out.contains("login is optional — enter connects · esc cancels"),
            "optional login hint:\n{out}"
        );
    }

    #[test]
    fn add_node_requires_a_host_and_a_username_for_a_password() {
        let ctx = ctx();
        let mut app = unlocked();
        app.set_pane(Pane::Node);
        press(&ctx, &mut app, KeyCode::Char('a'));
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(app.add_node.is_some(), "empty host keeps the card open");
        assert_eq!(app.focus, Some(Focus::AddNodeUrl));
        let (_, msg) = app.note_get().expect("host note");
        assert!(msg.contains("host or URL"), "{msg}");

        type_str(&ctx, &mut app, "node.example");
        press(&ctx, &mut app, KeyCode::Tab);
        press(&ctx, &mut app, KeyCode::Tab);
        type_str(&ctx, &mut app, "s3cret");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(
            app.add_node.is_some(),
            "password without username stays open"
        );
        assert_eq!(app.focus, Some(Focus::AddNodeUser));
        let (_, msg) = app.note_get().expect("username note");
        assert!(msg.contains("username"), "{msg}");
    }

    #[test]
    fn tab_on_the_unlocked_node_pane_focuses_the_custom_host() {
        let ctx = ctx();
        let mut app = unlocked();
        app.set_pane(Pane::Node);
        press(&ctx, &mut app, KeyCode::Tab);
        assert_eq!(app.focus, Some(Focus::NodeUrl));
        // `a` is a URL character once the custom field has the keys.
        press(&ctx, &mut app, KeyCode::Char('a'));
        assert!(app.add_node.is_none());
        assert_eq!(app.node_url, "a");
        let out = draw(&app, 100, 30);
        assert!(out.contains("a add"), "footer advertises add:\n{out}");
    }

    /// The local node is one extra row after the curated remotes, and it is
    /// a keyword for the launcher rather than a URL to dial.
    #[test]
    fn node_picker_last_row_is_the_local_node() {
        let mut app = App::new();
        app.lock_pane = Some(Pane::Node);
        app.focus = None;
        let remotes = xmrtui_core::nodes::all(app.network_idx, None).count();
        app.node_sel = remotes;
        assert_eq!(
            crate::pick_node(&app),
            Some((app.network_idx, "local".to_string()))
        );
    }

    /// `n` narrows the list to one network: the rows, the title and the
    /// local row all follow what is shown, and a filtered pick still knows
    /// which chain its row belongs to.
    #[test]
    fn the_node_list_filters_to_one_network() {
        let ctx = ctx();
        let mut app = App::new();
        app.lock_pane = Some(Pane::Node);

        // All → mainnet. The local child runs on mainnet, so its row is
        // still part of the list.
        press(&ctx, &mut app, KeyCode::Char('n'));
        assert_eq!(app.node_net, Some(0));
        assert!(app.node_rows().iter().all(|(net, _)| *net == 0));
        assert!(app.local_row_shown());
        let out = draw(&app, 100, 24);
        assert!(out.contains("mainnet only"), "{out}");
        assert!(!out.contains("38089"), "no stagenet host:\n{out}");

        // Mainnet → stagenet. The local row goes: the child would run on
        // mainnet, which is not what the list is showing.
        press(&ctx, &mut app, KeyCode::Char('n'));
        assert_eq!(app.node_net, Some(1));
        assert!(app.node_rows().iter().all(|(net, _)| *net == 1));
        assert!(!app.local_row_shown());
        let rows = app.node_rows().len();
        app.node_sel = rows;
        assert_eq!(crate::pick_node(&app), None, "no local row to fall back to");
        let out = draw(&app, 100, 24);
        assert!(out.contains("stagenet only"), "{out}");
        assert!(!out.contains("18089"), "no mainnet host:\n{out}");

        // A filtered row is still a row of its own network: locked, the
        // pick moves the app there.
        app.node_sel = 1;
        press(&ctx, &mut app, KeyCode::Enter);
        assert_eq!(app.network_idx, 1);
        assert!(app.local_row_shown(), "the child is on stagenet now");

        // The pick closes the picker; the filter outlives it.
        app.lock_pane = Some(Pane::Node);
        press(&ctx, &mut app, KeyCode::Char('n'));
        assert_eq!(app.node_net, Some(2), "testnet");
        press(&ctx, &mut app, KeyCode::Char('n'));
        assert_eq!(app.node_net, None, "every network again");
    }

    /// The list is not one network: a pick from further down carries the
    /// network it belongs to, so a stagenet host cannot be dialled as a
    /// mainnet node.
    #[test]
    fn node_picker_names_each_rows_network() {
        let mut app = App::new();
        app.lock_pane = Some(Pane::Node);
        app.focus = None;
        let rows: Vec<(usize, String)> = xmrtui_core::nodes::all(app.network_idx, None)
            .map(|(net, r)| (net, r.url()))
            .collect();
        let stage = rows
            .iter()
            .position(|(net, _)| *net == 1)
            .expect("a stagenet row");
        app.node_sel = stage;
        assert_eq!(crate::pick_node(&app), Some(rows[stage].clone()));

        // The mainnet rows are still first, so the default highlight does
        // not move to another network when the wallet was just opened.
        assert_eq!(rows[0].0, app.network_idx);
    }

    /// Enter on a row from another network is a switch as well as a dial:
    /// the two chains have different ports and keys, and dialling a
    /// stagenet host as mainnet only earns a refusal.
    #[test]
    fn picking_another_networks_node_switches_a_locked_wallet() {
        let ctx = ctx();
        let mut app = App::new();
        app.lock_pane = Some(Pane::Node);
        app.focus = None;
        app.node_sel = xmrtui_core::nodes::all(app.network_idx, None)
            .position(|(net, _)| net == 1)
            .expect("a stagenet row");
        press(&ctx, &mut app, KeyCode::Enter);
        assert_eq!(app.network_idx, 1, "the pick switched the network");
        assert_eq!(app.u_daemon, "http://127.0.0.1:38081");
    }

    /// With a wallet open the keys belong to the chain that was loaded, so
    /// the same pick says why it cannot move instead of connecting.
    #[test]
    fn picking_another_networks_node_is_refused_once_open() {
        let ctx = ctx();
        let mut app = unlocked();
        app.set_pane(Pane::Node);
        app.focus = None;
        app.node_sel = xmrtui_core::nodes::all(app.network_idx, None)
            .position(|(net, _)| net == 1)
            .expect("a stagenet row");
        press(&ctx, &mut app, KeyCode::Enter);
        assert_eq!(app.network_idx, 0, "the network did not move");
        let (_, msg) = app.note_get().expect("the refusal is on screen");
        assert!(msg.contains("lock the wallet"), "{msg}");
    }

    /// On the swap pane the letter keys belong to the payout buffer:
    /// `^N`/`^R`/`^A` are the actions, never the bare letters. `c` is a
    /// letter in an address, so it types here too, even with a trade up.
    #[test]
    fn swap_letters_stay_in_the_payout_buffer() {
        let ctx = ctx();
        let mut app = App::new();
        app.unlocked = true;
        app.set_pane(Pane::Swap);
        app.focus = Some(Focus::SwPayout);
        app.swap.to = "xmr".to_string();
        app.swap.trade = Some(a_trade());
        type_str(&ctx, &mut app, "nrac");
        assert_eq!(app.swap.payout_addr, "nrac");
        assert!(app.prompt.is_empty(), "no shortcut ate a letter");
        assert!(
            ctx.shared.lock().unwrap().notice.is_empty(),
            "typing c in the address did not copy"
        );
    }

    /// A live trade makes the deposit card the subject. `c` must copy the
    /// address even though the amount field kept the keyboard, and it
    /// must not leave the letter behind in the buffer.
    #[test]
    fn c_on_a_live_swap_copies_the_deposit_instead_of_typing() {
        let ctx = ctx();
        let mut app = App::new();
        app.unlocked = true;
        app.set_pane(Pane::Swap);
        app.focus = Some(Focus::SwAmount);
        app.swap.amount = "0.5".to_string();
        app.swap.trade = Some(a_trade());
        press(&ctx, &mut app, KeyCode::Char('c'));
        assert_eq!(app.swap.amount, "0.5", "the field kept its text");
        let sh = ctx.shared.lock().unwrap();
        assert!(
            sh.notice.contains("copied"),
            "copy confirmed: {:?}",
            sh.notice
        );
    }

    /// A trade arriving is the moment the form stops being what the user
    /// is editing: the card's `c` and Enter take over until Tab.
    #[test]
    fn a_new_trade_takes_the_cursor_out_of_the_form() {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let mut app = App::new();
        app.unlocked = true;
        app.set_pane(Pane::Swap);
        app.focus = Some(Focus::SwAmount);
        shared.lock().unwrap().swap_trade = Some(a_trade());
        crate::refresh_view(&shared, &mut app);
        assert!(app.focus.is_none(), "the card is the subject now");
        assert_eq!(
            app.swap.trade.as_ref().map(|t| t.trade_id.as_str()),
            Some("CG-ABC123")
        );
    }

    /// With a trade up, esc puts the card's form down before it leaves
    /// the pane: the deposit card is the subject, and a second esc backs
    /// out to the balance.
    #[test]
    fn esc_on_a_live_swap_returns_to_the_deposit_card() {
        let ctx = ctx();
        let mut app = App::new();
        app.unlocked = true;
        app.set_pane(Pane::Swap);
        app.swap.trade = Some(a_trade());
        app.focus = Some(Focus::SwAmount);
        press(&ctx, &mut app, KeyCode::Esc);
        assert_eq!(app.pane, Pane::Swap, "the pane stays");
        assert_eq!(app.focus, None, "the form lets go");
        press(&ctx, &mut app, KeyCode::Esc);
        assert_eq!(app.pane, Pane::Balance, "the second esc backs out");
    }

    /// `r` re-quotes on the amount field instead of typing a letter into
    /// a number, and an edited amount makes the old quote stale.
    #[test]
    fn r_on_the_amount_re_quotes_and_an_edit_makes_it_stale() {
        let ctx = ctx();
        let mut app = App::new();
        app.unlocked = true;
        app.set_pane(Pane::Swap);
        app.swap.from = "btc".to_string();
        app.swap.to = "xmr".to_string();
        app.swap.amount = "0.5".to_string();
        app.swap.rate = Some(xmrtui_core::swap::Rate {
            rail: xmrtui_core::swap::Rail::CypherGoat,
            rate_mode: xmrtui_core::swap::RateMode::Floating,
            trade_id: "est".to_string(),
            min_from: 0.0,
            amount_from: 0.5,
            amount_to: 0.5,
            provider: "Bitania".to_string(),
            quotes: vec![],
        });
        app.focus = Some(Focus::SwAmount);
        assert!(crate::swap_quote_matches(&app), "the quote is current");
        press(&ctx, &mut app, KeyCode::Char('r'));
        assert_eq!(app.swap.amount, "0.5", "the letter did not land in it");
        let started = app.swap.message == xmrtui_core::swap::NO_KEY
            || ctx.shared.lock().unwrap().swap_msg == "quoting…";
        assert!(started, "the key asked for a fresh quote");
        app.swap.amount = "0.6".to_string();
        assert!(
            !crate::swap_quote_matches(&app),
            "the quote priced the old amount"
        );
    }

    /// A finished trade asks for a fresh quote instead of creating a
    /// second order from the estimate it was made from.
    #[test]
    fn enter_on_a_done_trade_quotes_instead_of_creating() {
        let ctx = ctx();
        let mut app = App::new();
        app.unlocked = true;
        app.set_pane(Pane::Swap);
        let mut trade = a_trade();
        trade.status = xmrtui_core::swap::TradeStatus::Finished;
        app.swap.trade = Some(trade);
        app.swap.rate = Some(xmrtui_core::swap::Rate {
            rail: xmrtui_core::swap::Rail::CypherGoat,
            rate_mode: xmrtui_core::swap::RateMode::Floating,
            trade_id: "est".to_string(),
            min_from: 0.0,
            amount_from: 0.01,
            amount_to: 0.5,
            provider: "Bitania".to_string(),
            quotes: vec![],
        });
        app.swap.amount.clear();
        press(&ctx, &mut app, KeyCode::Enter);
        assert_eq!(
            app.swap.message, "enter an amount first",
            "the quote path ran, not create"
        );
    }

    /// A live trade keeps its deposit address when `r` is pressed: the
    /// key is for re-quoting, not for throwing the card away.
    #[test]
    fn r_on_a_live_trade_keeps_the_deposit() {
        let ctx = ctx();
        let mut app = App::new();
        app.unlocked = true;
        app.set_pane(Pane::Swap);
        app.swap.trade = Some(a_trade());
        app.focus = Some(Focus::SwAmount);
        app.swap.amount = "0.5".to_string();
        press(&ctx, &mut app, KeyCode::Char('r'));
        assert_eq!(
            app.swap.trade.as_ref().map(|t| t.trade_id.as_str()),
            Some("CG-ABC123")
        );
        assert_eq!(app.swap.amount, "0.5r", "the field still takes letters");
    }

    /// The minimum the quote named is enforced before a request is made:
    /// the service answers below it with a 400 whose body says nothing.
    #[test]
    fn enter_below_the_minimum_asks_for_a_bigger_amount() {
        let ctx = ctx();
        let mut app = App::new();
        app.unlocked = true;
        app.set_pane(Pane::Swap);
        app.swap.from = "xmr".to_string();
        app.swap.to = "btc".to_string();
        app.swap.payout_addr = "1BoatSLRHtKNngkdXEeobR76b53LETtpyT".to_string();
        app.swap.amount = "0.01".to_string();
        // The typed amount is the deposit sent to the provider; the 2% dev
        // fee is added on top rather than subtracted from the swap amount.
        let deposit = 0.01;
        app.swap.rate = Some(xmrtui_core::swap::Rate {
            rail: xmrtui_core::swap::Rail::CypherGoat,
            rate_mode: xmrtui_core::swap::RateMode::Floating,
            trade_id: "est".to_string(),
            min_from: 0.01886,
            amount_from: deposit,
            amount_to: 0.00006,
            provider: "Bitania".to_string(),
            quotes: vec![xmrtui_core::swap::Quote {
                provider: "Bitania".to_string(),
                amount_to: 0.00006,
                kyc_level: 0,
            }],
        });
        press(&ctx, &mut app, KeyCode::Enter);
        assert_eq!(
            app.swap.message,
            format!(
                "{} is below the {} XMR minimum",
                crate::trim_num(deposit),
                crate::trim_num(0.01886)
            ),
            "the form says how to pass, not a bare 400"
        );
        // set_swap_msg mirrors the note into the shared state so the next
        // refresh does not wipe it; what must not appear is the create path.
        assert!(
            !ctx.shared.lock().unwrap().swap_msg.contains("creating"),
            "nothing was sent"
        );
    }

    /// A re-quote re-ranks the partners, so the row the user picked has
    /// to be found by name again: an index would quietly re-point the
    /// order at a different exchange.
    #[test]
    fn a_requote_keeps_the_picked_exchange_picked() {
        use std::sync::{Arc, Mutex};

        fn rate(id: &str, shows: &[&str]) -> xmrtui_core::swap::Rate {
            xmrtui_core::swap::Rate {
                rail: xmrtui_core::swap::Rail::CypherGoat,
                rate_mode: xmrtui_core::swap::RateMode::Floating,
                trade_id: id.to_string(),
                min_from: 0.0,
                amount_from: 0.5,
                amount_to: 0.5,
                provider: shows[0].to_string(),
                quotes: shows
                    .iter()
                    .map(|s| xmrtui_core::swap::Quote {
                        provider: s.to_string(),
                        amount_to: 0.5,
                        kyc_level: 0,
                    })
                    .collect(),
            }
        }

        let shared = Arc::new(Mutex::new(Shared::default()));
        let mut app = App::new();
        app.unlocked = true;
        app.set_pane(Pane::Swap);
        app.swap.rate = Some(rate("est1", &["Alpha", "Beta"]));
        app.quote_sel = 1; // Beta picked, at the old second row
        shared.lock().unwrap().swap_rate = Some(rate("est2", &["Beta", "Alpha"]));
        crate::refresh_view(&shared, &mut app);
        assert_eq!(app.quote_sel, 0, "Beta is still the pick, now first");

        // The same edit when the picked exchange dropped out of the new
        // quote: the choice goes back to the best row rather than
        // silently landing on whoever took the old index.
        app.swap.rate = Some(rate("est2", &["Beta", "Alpha"]));
        app.quote_sel = 1; // Alpha
        shared.lock().unwrap().swap_rate = Some(rate("est3", &["Gamma", "Delta"]));
        crate::refresh_view(&shared, &mut app);
        assert_eq!(app.quote_sel, 0, "a vanished pick falls back to best");
    }

    /// `/swap` opens on the pair, not on the amount: the pair is the
    /// choice the rest of the pane hangs on. The amount is the form's
    /// last line, so the Enter that fetches a quote is where a Tab walk
    /// ends, instead of the payout field whose Enter opens a list.
    #[test]
    fn a_swap_opens_on_the_pair_and_ends_on_the_amount() {
        let ctx = ctx();
        let mut app = App::new();
        app.unlocked = true;
        type_str(&ctx, &mut app, "/swap");
        press(&ctx, &mut app, KeyCode::Enter);
        assert_eq!(app.pane, Pane::Swap);
        assert_eq!(app.focus, Some(Focus::SwFrom), "/swap starts at the pair");
        app.cycle_focus();
        assert_eq!(app.focus, Some(Focus::SwTo));
        app.cycle_focus();
        assert_eq!(app.focus, Some(Focus::SwPayout));
        app.cycle_focus();
        assert_eq!(app.focus, Some(Focus::SwAmount), "the amount is last");
        app.cycle_focus();
        assert_eq!(app.focus, Some(Focus::SwFrom), "and wraps to the pair");

        app.swap.from = "btc".to_string();
        app.swap.to = "xmr".to_string();
        let out = draw(&app, 100, 30);
        let payout = out
            .lines()
            .position(|l| l.contains("receive to"))
            .expect("the payout row");
        let amount = out
            .lines()
            .position(|l| l.contains("sell amount"))
            .expect("the amount row");
        assert!(
            amount > payout,
            "the amount sits below the address it pays:\n{out}"
        );
    }

    /// A number typed on the swap form is the amount, wherever the cursor
    /// was: the other fields are picked from lists, so typing there would
    /// only put a digit into a ticker.
    #[test]
    fn a_digit_on_the_swap_form_opens_the_amount() {
        let ctx = ctx();
        let mut app = App::new();
        app.unlocked = true;
        app.set_pane(Pane::Swap);
        app.focus = Some(Focus::SwFrom);
        press(&ctx, &mut app, KeyCode::Char('5'));
        assert_eq!(app.focus, Some(Focus::SwAmount), "the digit is the amount");
        assert_eq!(app.swap.amount, "5");
        assert_eq!(app.swap.from, "btc", "and not a ticker");
        press(&ctx, &mut app, KeyCode::Char('0'));
        assert_eq!(app.swap.amount, "50", "the field keeps the typing");

        // A command being written is not the amount.
        app.focus = None;
        app.prompt.clear();
        type_str(&ctx, &mut app, "/swap");
        press(&ctx, &mut app, KeyCode::Char('1'));
        assert_eq!(app.prompt, "/swap1");
        assert_eq!(app.swap.amount, "50");
    }

    #[test]
    fn ctrl_a_switches_the_payout_field_between_name_and_address() {
        let ctx = ctx();
        let mut app = App::new();
        app.unlocked = true;
        app.set_pane(Pane::Swap);
        app.focus = Some(Focus::SwPayout);
        app.swap.to = "xmr".to_string();
        assert!(!app.swap.show_payout_addr);
        crate::handle_key(&ctx, &mut app, KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert!(app.swap.show_payout_addr);
    }

    /// `r` on the receive pane edits the name in place: the highlight is
    /// the address, so the only thing typed is the label. On the main
    /// address there is nothing to name, so it says why instead.
    #[test]
    fn r_on_the_receive_pane_edits_the_name_in_place() {
        let ctx = ctx();
        let mut app = App::new();
        app.unlocked = true;
        app.set_pane(Pane::Receive);
        app.view.known = 1;
        app.receive_index = Some(1);
        app.view.labels.insert((0, 1), "rent".to_string());
        press(&ctx, &mut app, KeyCode::Char('r'));
        assert_eq!(app.naming, Some(1));
        assert_eq!(app.prompt, "rent", "the old name is the starting point");
        assert!(app.focus.is_none(), "the footer bar owns typing");
        // A letter is a letter: `c` and `n` must reach the buffer, not
        // copy or hand out an address.
        press(&ctx, &mut app, KeyCode::Backspace);
        press(&ctx, &mut app, KeyCode::Char('c'));
        press(&ctx, &mut app, KeyCode::Char('n'));
        assert_eq!(app.prompt, "rencn");
        assert_eq!(app.view.known, 1, "no address was handed out");
        // The bar says which address and where the caret is, in place of
        // the key hints the pane shows when nothing is being typed.
        let (frame, caret) = draw_with_cursor(&app, 100, 30);
        assert!(frame.contains("name sub 1: rencn"), "{frame}");
        assert!(caret.is_some(), "the bar shows a caret");
        // esc leaves the stored name alone and closes the editor.
        press(&ctx, &mut app, KeyCode::Esc);
        assert_eq!(app.naming, None);
        assert!(app.prompt.is_empty());
        assert_eq!(
            app.view.labels.get(&(0, 1)).map(String::as_str),
            Some("rent")
        );

        let mut app = App::new();
        app.unlocked = true;
        app.set_pane(Pane::Receive);
        app.receive_index = Some(0);
        press(&ctx, &mut app, KeyCode::Char('r'));
        assert_eq!(app.naming, None, "the main address takes no name");
        assert!(app.prompt.is_empty());
    }

    /// `r` on `/outputs` edits a coin's name in the same bar the address
    /// labels use, prefilled, and esc leaves the stored name alone.
    #[test]
    fn a_coin_is_named_in_place() {
        let ctx = ctx();
        let mut app = unlocked();
        app.view.outputs = vec![OutputRow {
            key_image: [7; 32],
            amount: 2_000_000_000_000,
            height: 3_000_100,
            subaddress: None,
            frozen: false,
            label: "rent".to_string(),
        }];
        app.set_pane(Pane::Outputs);
        press(&ctx, &mut app, KeyCode::Char('r'));
        assert_eq!(app.out_naming, Some([7; 32]));
        assert_eq!(app.prompt, "rent", "the old name is the starting point");
        assert_eq!(app.naming, None, "a coin is not a subaddress");
        press(&ctx, &mut app, KeyCode::Char('!'));
        let (frame, caret) = draw_with_cursor(&app, 110, 30);
        assert!(frame.contains("name coin: rent!"), "{frame}");
        assert!(caret.is_some(), "the bar shows a caret");
        assert!(
            frame.contains("savings") || frame.contains("rent"),
            "the table row keeps the stored name while editing:\n{frame}"
        );
        press(&ctx, &mut app, KeyCode::Esc);
        assert_eq!(app.out_naming, None);
        assert!(app.prompt.is_empty());
        assert_eq!(
            app.view.outputs[0].label, "rent",
            "esc did not reach the wallet"
        );
    }

    /// `p` in the detail hands over a proof in the order `check_tx_key`
    /// takes it; a batch can only supply the txid and key, and an
    /// incoming payment has neither half.
    #[test]
    fn p_copies_a_proof_from_the_detail() {
        let ctx = ctx();
        let mut app = unlocked();
        let addr = {
            let (keys, _) = xmrtui_core::wallet::Keys::generate_mnemonic();
            xmrtui_core::wallet::OpenWallet::new(keys, monero_address::Network::Mainnet, 0)
                .address()
        };
        app.hist_sel = 1;
        app.show_tx = true;
        app.view.history[1].tx_key = Some("ab".repeat(32));
        app.view.history[1].label = format!("sent to {addr}");
        press(&ctx, &mut app, KeyCode::Char('p'));
        {
            let sh = ctx.shared.lock().unwrap();
            assert!(
                sh.notice.contains("/check"),
                "the triple is explained: {:?}",
                sh.notice
            );
        }

        app.view.history[1].label = "sent to 3 recipients".to_string();
        press(&ctx, &mut app, KeyCode::Char('p'));
        {
            let sh = ctx.shared.lock().unwrap();
            assert!(
                sh.notice.contains("add the recipient's address"),
                "a batch says what is missing: {:?}",
                sh.notice
            );
        }

        app.hist_sel = 0;
        press(&ctx, &mut app, KeyCode::Char('p'));
        {
            let sh = ctx.shared.lock().unwrap();
            assert!(
                sh.notice.contains("no tx key"),
                "incoming has no proof: {:?}",
                sh.notice
            );
        }
    }

    #[test]
    fn check_names_a_missing_part_and_a_missing_node() {
        let ctx = ctx();
        let mut app = App::new();
        type_str(&ctx, &mut app, "/check deadbeef 11");
        press(&ctx, &mut app, KeyCode::Enter);
        let note = ctx.shared.lock().unwrap().notice.clone();
        assert!(note.contains("usage: /check"), "{note}");

        // A full triple with no daemon fails at the node, not by
        // pretending the proof is wrong.
        type_str(&ctx, &mut app, "/check deadbeef 11 4AdUnd");
        press(&ctx, &mut app, KeyCode::Enter);
        let (_, note) = app.note_get().expect("node notice");
        assert!(note.contains("connect a node"), "{note}");
    }

    #[test]
    fn close_command_and_ctrl_w_return_to_the_wallet_list() {
        let ctx = ctx();
        let mut app = unlocked();
        app.view.address =
            "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQ2rS4tU6vW9xY".to_string();
        app.pane = Pane::Send;
        app.focus = Some(Focus::SAddr);
        assert!(!crate::handle_key(
            &ctx,
            &mut app,
            KeyCode::Char('w'),
            KeyModifiers::CONTROL
        ));
        assert!(!app.unlocked && !app.form_open && app.focus.is_none());
        assert!(app.view.address.is_empty(), "secrets scrubbed");
        let note = ctx.shared.lock().unwrap().notice.clone();
        assert!(note.contains("wallet closed"), "{note}");

        // Plain `w` is the everyday key on an idle pane, and the footer
        // names it on the dashboard.
        let mut app = unlocked();
        let out = super::draw(&app, 120, 30);
        let footer = out.lines().last().unwrap_or_default();
        assert!(
            footer.contains("w/esc close"),
            "footer names w and esc:\n{footer}"
        );
        assert!(!press(&ctx, &mut app, KeyCode::Char('w')));
        assert!(!app.unlocked && !app.form_open && app.focus.is_none());
        assert!(app.view.address.is_empty(), "secrets scrubbed");

        // `/close` is the command spelling of the same action.
        let mut app = unlocked();
        type_str(&ctx, &mut app, "/close");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(!app.unlocked);
        assert!(!app.form_open);
        assert!(app.focus.is_none());
        let out = super::draw(&app, 100, 30);
        assert!(out.contains("your keys, your coins"), "shelf:\n{out}");
        assert!(!out.contains("password"), "not the unlock form:\n{out}");

        // Typed while already locked it says there is nothing to close.
        let mut app = App::new();
        type_str(&ctx, &mut app, "/close");
        press(&ctx, &mut app, KeyCode::Enter);
        let (_, note) = app.note_get().expect("nothing-to-close note");
        assert!(note.contains("nothing to close"), "{note}");
    }

    #[test]
    fn ctrl_c_quits() {
        let ctx = ctx();
        let mut app = App::new();
        assert!(crate::handle_key(
            &ctx,
            &mut app,
            KeyCode::Char('c'),
            KeyModifiers::CONTROL
        ));
    }

    #[test]
    fn tab_and_arrows_cycle_main_menu_tabs_and_footer_names_them() {
        let ctx = ctx();
        let mut app = unlocked();

        // Dashboard footer advertises tab/←→ navigation.
        let out = super::draw(&app, 120, 30);
        let footer = out.lines().last().unwrap_or_default();
        assert!(
            footer.contains("tab/←→ tabs"),
            "footer names tab/←→ tabs:\n{footer}"
        );

        // Tab from Balance moves to Send; on Send (which has form fields),
        // Tab focuses the first field while Right still advances the tab.
        assert_eq!(app.pane, Pane::Balance);
        press(&ctx, &mut app, KeyCode::Tab);
        assert_eq!(app.pane, Pane::Send);
        press(&ctx, &mut app, KeyCode::Tab);
        assert_eq!(app.pane, Pane::Send);
        assert_eq!(app.focus, Some(Focus::SAddr));

        // Esc leaves the field so Right/Left can step through tabs again.
        app.focus = None;
        press(&ctx, &mut app, KeyCode::Right);
        assert_eq!(app.pane, Pane::Receive);
        press(&ctx, &mut app, KeyCode::Left);
        assert_eq!(app.pane, Pane::Send);
        press(&ctx, &mut app, KeyCode::Left);
        assert_eq!(app.pane, Pane::Balance);

        // Wrapping backwards from Balance lands on Miner; Tab wraps back to Balance.
        press(&ctx, &mut app, KeyCode::BackTab);
        assert_eq!(app.pane, Pane::Miner);
        press(&ctx, &mut app, KeyCode::Tab);
        assert_eq!(app.pane, Pane::Balance);
    }

    #[test]
    fn fiat_code_can_be_typed_in_every_amount_field() {
        let ctx = ctx();
        let mut app = unlocked();
        app.set_pane(Pane::Send);
        app.focus = Some(Focus::SAmount);
        type_str(&ctx, &mut app, "50 eur");
        assert_eq!(app.s_amount, "50 eur", "send amount");

        app.open_request_card(None);
        type_str(&ctx, &mut app, "50 eur");
        assert_eq!(
            app.request_card.as_ref().map(|c| c.amount.as_str()),
            Some("50 eur"),
            "request card"
        );

        app.open_donate_card(None);
        type_str(&ctx, &mut app, "50 eur");
        assert_eq!(
            app.donate_card.as_ref().map(|c| c.amount.as_str()),
            Some("50 eur"),
            "donate card"
        );

        let mut app = unlocked();
        app.set_pane(Pane::Swap);
        app.focus = Some(Focus::SwAmount);
        type_str(&ctx, &mut app, "50 eur");
        assert_eq!(app.swap.amount, "50 eur", "swap amount");
    }

    #[test]
    fn send_command_keeps_a_non_default_fiat_amount_for_the_quote() {
        let ctx = ctx();
        let mut app = unlocked();
        app.view.xmr_price = Some(usd_price(100.0));
        type_str(&ctx, &mut app, "/send 50 eur 4AGJ");
        press(&ctx, &mut app, KeyCode::Enter);
        assert_eq!(app.pane, Pane::Send);
        assert_eq!(app.s_amount, "50 eur");
        assert_eq!(app.s_addr, "4AGJ");
        assert!(app.send_confirm.is_none(), "no review before the quote");
        let (_, msg) = app.note_get().expect("fetching note");
        assert!(msg.contains("fetching XMR/EUR"), "{msg}");
    }

    #[test]
    fn donate_card_takes_fiat_text_and_ctrl_c_copies() {
        let ctx = ctx();
        let mut app = unlocked();
        app.open_donate_card(None);
        // With an empty amount field, bare `c` copies the address instead
        // of typing into the field.
        assert!(!press(&ctx, &mut app, KeyCode::Char('c')));
        assert_eq!(
            app.donate_card.as_ref().map(|c| c.amount.as_str()),
            Some("")
        );
        let note = ctx.shared.lock().unwrap().notice.clone();
        assert!(note.contains("copied donation address"), "{note}");

        // Once an amount is being typed, `c` is part of a currency code.
        type_str(&ctx, &mut app, "10 cad");
        assert_eq!(
            app.donate_card.as_ref().map(|c| c.amount.as_str()),
            Some("10 cad")
        );
        // The chord copies the fixed address instead of quitting.
        ctx.shared.lock().unwrap().notice.clear();
        assert!(!crate::handle_key(
            &ctx,
            &mut app,
            KeyCode::Char('c'),
            KeyModifiers::CONTROL
        ));
        assert_eq!(
            app.donate_card.as_ref().map(|c| c.amount.as_str()),
            Some("10 cad")
        );
        let note = ctx.shared.lock().unwrap().notice.clone();
        assert!(note.contains("copied donation address"), "{note}");

        // Symbols and spaces reach the buffer too.
        app.open_donate_card(None);
        type_str(&ctx, &mut app, "$25");
        assert_eq!(
            app.donate_card.as_ref().map(|c| c.amount.as_str()),
            Some("$25")
        );
    }

    #[test]
    fn q_quits_when_idle_and_never_eats_typing() {
        let ctx = ctx();
        // Locked welcome screen: idle `q` quits.
        let mut app = App::new();
        assert!(press(&ctx, &mut app, KeyCode::Char('q')));

        // Unlocked dashboard and idle panes: `q` quits.
        let mut app = unlocked();
        app.unlocked = true;
        assert!(press(&ctx, &mut app, KeyCode::Char('q')));

        let mut app = unlocked();
        app.unlocked = true;
        app.set_pane(Pane::Receive);
        assert!(press(&ctx, &mut app, KeyCode::Char('q')));

        // Focused field: `q` types into the buffer rather than quitting.
        let mut app = unlocked();
        app.unlocked = true;
        app.set_pane(Pane::Send);
        app.focus = Some(Focus::SAddr);
        assert!(!press(&ctx, &mut app, KeyCode::Char('q')));
        assert_eq!(app.s_addr, "q");

        // Slash prompt open: `/q` types into the prompt rather than quitting early.
        let mut app = unlocked();
        app.unlocked = true;
        press(&ctx, &mut app, KeyCode::Char('/'));
        assert!(!press(&ctx, &mut app, KeyCode::Char('q')));
        assert_eq!(app.prompt, "/q");

        // Naming a subaddress: `q` types into the name.
        let mut app = unlocked();
        app.unlocked = true;
        app.begin_name(1, None);
        assert!(!press(&ctx, &mut app, KeyCode::Char('q')));
        assert_eq!(app.prompt, "q");

        // Modal picker (fiat): `q` filters currencies rather than quitting.
        let mut app = unlocked();
        app.unlocked = true;
        app.open_fiat_picker(None);
        assert!(!press(&ctx, &mut app, KeyCode::Char('q')));
        assert!(app.fiat_picker.is_some());

        // Debug console: plain text input stays on screen.
        let mut app = unlocked();
        app.unlocked = true;
        app.set_pane(Pane::Debug);
        assert!(!press(&ctx, &mut app, KeyCode::Char('q')));
        assert_eq!(app.prompt, "q");
    }

    #[test]
    fn slash_palette_scrolls_through_all_commands() {
        let ctx = ctx();
        let mut app = unlocked();
        app.unlocked = true;
        press(&ctx, &mut app, KeyCode::Char('/'));
        assert!(app.menu_open());
        let total = app.menu_matches().len();
        assert!(total > 20, "expected full command list, got {total}");

        // On a 24-row terminal, the palette indicates total count and scrolls.
        let out = super::draw(&app, 100, 24);
        assert!(
            out.contains(&format!("1/{total}")),
            "palette shows position and total count:\n{out}"
        );

        // Up from 0 wraps straight to the final command (`/exit`).
        press(&ctx, &mut app, KeyCode::Up);
        assert_eq!(app.menu_sel, total - 1);
        let scrolled = super::draw(&app, 100, 24);
        assert!(
            scrolled.contains("/exit"),
            "scrolling reaches the last command:\n{scrolled}"
        );
        assert!(
            scrolled.contains(&format!("{total}/{total}")),
            "palette header updates to last item:\n{scrolled}"
        );

        // Clicking a scrolled row targets that command's real index, not row 0.
        let (x, y) =
            super::find_hit(&app, 100, 24, |h| h == Hit::Menu(total - 1)).expect("last row hit");
        assert_eq!(app.click(x, y), Some(crate::tui::Click::Menu));
        assert_eq!(app.menu_sel, total - 1);

        // Home/End jump cleanly to the ends; wheel scrolls the palette.
        press(&ctx, &mut app, KeyCode::Home);
        assert_eq!(app.menu_sel, 0);
        app.wheel(false);
        assert_eq!(app.menu_sel, 1);
        press(&ctx, &mut app, KeyCode::End);
        assert_eq!(app.menu_sel, total - 1);

        // Tall terminal fits all commands at once without truncation.
        let tall = super::draw(&app, 100, 60);
        assert!(tall.contains("/send"), "first command shown:\n{tall}");
        assert!(tall.contains("/exit"), "last command shown:\n{tall}");
    }

    #[test]
    fn slash_opens_palette_from_empty_unlocked_field_and_locked_node_pane() {
        let ctx = ctx();
        // Empty field on unlocked Send pane gives up `/` to the palette.
        let mut app = unlocked();
        app.unlocked = true;
        app.set_pane(Pane::Send);
        app.focus = Some(Focus::SFrom);
        press(&ctx, &mut app, KeyCode::Char('/'));
        assert!(app.menu_open());
        assert_eq!(app.prompt, "/");
        assert!(app.s_from.is_empty());

        // Non-empty `from` field keeps `/` for `account/minor` syntax.
        let mut app = unlocked();
        app.unlocked = true;
        app.set_pane(Pane::Send);
        app.focus = Some(Focus::SFrom);
        type_str(&ctx, &mut app, "0/1");
        assert!(!app.menu_open());
        assert_eq!(app.s_from, "0/1");

        // Locked node picker still displays the `/` palette when opened.
        let mut app = App::new();
        app.lock_pane = Some(Pane::Node);
        press(&ctx, &mut app, KeyCode::Char('/'));
        assert!(app.menu_open());
        let out = super::draw(&app, 100, 30);
        assert!(out.contains("/create"), "locked palette renders:\n{out}");
    }

    #[test]
    fn send_review_shows_fiat_conversion_for_single_recipient() {
        let mut app = unlocked();
        app.set_pane(Pane::Send);
        app.view.xmr_price = Some(super::usd_price(200.0));
        app.send_confirm = Some(crate::tui::SendConfirm {
            request: vec![(app.view.address.clone(), "0.5".to_string())],
            recipients: vec![(app.view.address.clone(), 500_000_000_000)],
            total: 500_000_000_000,
            inputs_sum: 2_000_000_000_000,
            n_inputs: 1,
            fee: 30_000_000,
            change: 1_499_970_000_000,
            priority: xmrtui_core::wallet::FeeLevel::Normal,
            sweep: false,
            sweep_tx: None,
            sweep_below: None,
            picked_inputs: 0,
            source: xmrtui_core::wallet::SendSource::Aggregate,
        });
        let out = super::draw(&app, 100, 30);
        assert!(
            out.contains("≈ $100.00"),
            "single-recipient send review shows fiat conversion:\n{out}"
        );
    }

    #[test]
    fn refresh_view_updates_fiat_while_wallet_lock_is_held() {
        let ctx = ctx();
        let mut app = unlocked();
        app.unlocked = true;
        let (keys, _) = xmrtui_core::wallet::Keys::generate_mnemonic();
        let w = std::sync::Arc::new(tokio::sync::Mutex::new(
            xmrtui_core::wallet::OpenWallet::new(keys, monero_address::Network::Mainnet, 0),
        ));
        {
            let mut sh = ctx.shared.lock().unwrap();
            sh.wallet = Some(w.clone());
            sh.fiat = Some("usd".to_string());
            sh.price = Some(super::usd_price(100.0));
            sh.hist_prices.insert(
                "usd".to_string(),
                std::sync::Arc::new(xmrtui_core::price::HistSeries {
                    currency: "usd".to_string(),
                    from: 1_699_000_000,
                    to: 1_701_000_000,
                    points: vec![(1_700_000_000, 150.0)],
                }),
            );
        }
        // Hold the wallet lock to simulate an active background scan.
        let _guard = w.try_lock().expect("lock wallet");
        crate::refresh_view(&ctx.shared, &mut app);
        assert!(app.view.fiat_on, "fiat_on tracks sh.fiat");
        assert!(
            app.view
                .fiat_balance
                .as_deref()
                .is_some_and(|s| s.contains("$1,448.31")),
            "hero fiat_balance updates even while scan holds wallet lock: {:?}",
            app.view.fiat_balance
        );
        assert_eq!(
            app.view.history[0].fiat.as_deref(),
            Some("$300.00"),
            "history row fiat updates even while scan holds wallet lock"
        );
    }

    #[test]
    fn seed_reveals_even_when_scan_holds_wallet_lock() {
        let ctx = ctx();
        let mut app = unlocked();
        app.unlocked = true;
        let (keys, expected_words) = xmrtui_core::wallet::Keys::generate_mnemonic();
        let mut ow =
            xmrtui_core::wallet::OpenWallet::new(keys, monero_address::Network::Mainnet, 0);
        let tmp = std::env::temp_dir().join(format!(
            "xmrtui-seed-busy-{}-{}.xmr",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        ow.file = tmp.clone();
        ow.password = zeroize::Zeroizing::new("secret-pw".to_string());
        xmrtui_core::wallet::save(&ow).expect("save temp wallet");
        let identity = crate::WalletIdentity {
            file: ow.file.clone(),
            keys: ow.keys.clone(),
            network: ow.network,
        };
        let w = std::sync::Arc::new(tokio::sync::Mutex::new(ow));
        {
            let mut sh = ctx.shared.lock().unwrap();
            sh.wallet = Some(w.clone());
            sh.wallet_identity = Some(identity);
        }

        // Hold the wallet lock to simulate an active scan batch.
        let _guard = w.try_lock().expect("lock wallet");
        app.open_seed_card();
        type_str(&ctx, &mut app, "secret-pw");
        press(&ctx, &mut app, KeyCode::Enter);
        let (_, note) = app.note_get().expect("checking note");
        assert!(
            !note.contains("busy") && !note.contains("waiting for scan batch"),
            "must not block on scan batch: {note}"
        );

        // Completes without waiting for the scan batch to release the lock.
        // The password check is an Argon2 derivation; on a busy runner it can
        // take longer than a few seconds, so leave enough headroom for it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.seed_words.is_none() && std::time::Instant::now() < deadline {
            crate::refresh_view(&ctx.shared, &mut app);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(
            app.seed_words.as_deref().map(String::as_str),
            Some(expected_words.as_str()),
            "seed revealed while scan still holds wallet lock"
        );
    }

    #[test]
    fn send_from_field_walks_subaddresses_with_arrows_and_clicks() {
        let ctx = ctx();
        let mut app = unlocked();
        app.unlocked = true;
        app.view.known = 2;
        app.view.labels.insert((0, 1), "savings".to_string());
        app.view.labels.insert((0, 2), "rent".to_string());
        app.set_pane(Pane::Send);
        app.focus = Some(Focus::SFrom);

        let out = super::draw(&app, 100, 30);
        assert!(
            out.contains("all addresses"),
            "inline picker lists all:\n{out}"
        );
        assert!(out.contains("main"), "inline picker lists main:\n{out}");
        assert!(out.contains("sub 1"), "inline picker lists sub 1:\n{out}");
        assert!(
            out.contains("savings"),
            "inline picker shows subaddress label:\n{out}"
        );
        assert!(
            out.contains("↑↓ pick address"),
            "hint advertises arrow selection:\n{out}"
        );

        // Arrow down steps: all -> main -> sub 1 -> sub 2.
        press(&ctx, &mut app, KeyCode::Down);
        assert_eq!(app.s_from, "main");
        press(&ctx, &mut app, KeyCode::Down);
        assert_eq!(app.s_from, "1");
        press(&ctx, &mut app, KeyCode::Down);
        assert_eq!(app.s_from, "2");
        // Arrow up steps back to sub 1.
        press(&ctx, &mut app, KeyCode::Up);
        assert_eq!(app.s_from, "1");

        // Clicking a row in the inline selector picks that source.
        let (x, y) = super::find_hit(&app, 100, 30, |h| h == Hit::SendSource(1))
            .expect("main row hit target");
        app.click(x, y);
        assert_eq!(app.s_from, "main");
    }

    #[test]
    fn seed_card_renders_colored_numbered_pills_and_checksum() {
        let _guard = crate::theme::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = unlocked();
        app.unlocked = true;
        let words = (1..=25)
            .map(|i| format!("word{i:02}"))
            .collect::<Vec<_>>()
            .join(" ");
        app.open_seed_card();
        app.show_seed(zeroize::Zeroizing::new(words));

        let mut term =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 32)).expect("term");
        term.draw(|f| app.draw(f)).expect("draw");
        let buf = term.backend().buffer();
        let out = super::draw(&app, 100, 32);
        assert!(out.contains("01"), "first number shown:\n{out}");
        assert!(out.contains("word01"), "first word shown:\n{out}");
        assert!(out.contains("25"), "checksum number shown:\n{out}");
        assert!(out.contains("word25"), "checksum word shown:\n{out}");
        assert!(
            out.contains("word 25 is the checksum"),
            "checksum hint shown:\n{out}"
        );
        // Verify non-empty seed glyphs carry explicit palette colors (never Reset)
        // and that word tiles use the raised surface background.
        let p = crate::theme::palette();
        let mut surface_cells = 0usize;
        let mut checksum_ok_cells = 0usize;
        for y in 0..buf.area().height {
            for x in 0..buf.area().width {
                let cell = &buf[(x, y)];
                if !cell.symbol().trim().is_empty() {
                    assert_ne!(cell.fg, ratatui::style::Color::Reset);
                }
                if cell.bg == p.surface {
                    surface_cells += 1;
                    if cell.fg == p.ok {
                        checksum_ok_cells += 1;
                    }
                }
            }
        }
        assert!(surface_cells > 100, "seed words rendered as raised tiles");
        assert!(checksum_ok_cells > 0, "checksum/accent cells colored");
    }

    /// The local node starts at unlock when this machine chose it, when
    /// its chain is already on disk, or when the last node was local. The
    /// flag forces it for one run, `--no-local-node` and `x` on `/local`
    /// decline it, and an explicit `off` keeps it off.
    #[test]
    fn local_autostart_follows_the_chain_and_respects_a_stop() {
        // forced, disabled, pref, declined, saved_local, has_chain
        assert!(
            crate::local_auto_plan(true, true, Some(false), false, false, false),
            "--local-node forces it"
        );
        assert!(
            crate::local_auto_plan(false, false, Some(true), false, false, false),
            "the saved choice is followed"
        );
        assert!(
            crate::local_auto_plan(false, false, None, false, false, true),
            "a chain on disk is the choice that made it"
        );
        assert!(
            crate::local_auto_plan(false, false, None, false, true, false),
            "the previous node was local, so it is restored"
        );
        assert!(
            !crate::local_auto_plan(false, false, None, false, false, false),
            "never chosen and no chain: never started"
        );
        assert!(
            !crate::local_auto_plan(false, false, None, true, true, true),
            "x on /local means stopped for this session"
        );
        assert!(
            !crate::local_auto_plan(false, true, Some(true), false, true, true),
            "--no-local-node overrides everything for this run"
        );
        assert!(
            !crate::local_auto_plan(false, false, Some(false), false, true, true),
            "/set local off stays off"
        );
    }

    /// `on` and `off` are the two choices; an absent file is `None`, so
    /// the chain on disk decides rather than a default.
    #[test]
    fn local_preference_is_a_tri_state() {
        assert_eq!(crate::local_pref("on\n"), Some(true));
        assert_eq!(crate::local_pref(" ON "), Some(true));
        assert_eq!(crate::local_pref("off\n"), Some(false));
        assert_eq!(crate::local_pref(""), None);
        assert_eq!(crate::local_pref("maybe"), None);
    }

    #[test]
    fn fee_command_opens_a_picker_with_all_four_levels() {
        let ctx = ctx();
        let mut app = App::new();
        app.fee_level = xmrtui_core::wallet::FeeLevel::Elevated;
        type_str(&ctx, &mut app, "/fee");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(
            app.fee_picker.is_some(),
            "bare /fee opens the picker instead of cycling"
        );
        assert!(app.prompt.is_empty(), "the command leaves the prompt");
        let text = draw(&app, 100, 30);
        for level in ["low", "normal", "elevated", "priority"] {
            assert!(
                text.contains(level),
                "{level} missing from the picker:\n{text}"
            );
        }
        assert!(
            text.contains("● elevated"),
            "the cursor starts on the priority in force:\n{text}"
        );
        assert!(
            text.contains("preview · enter apply · esc cancel"),
            "the card names its keys:\n{text}"
        );

        // Arrows preview without saving; Esc restores the original priority.
        press(&ctx, &mut app, KeyCode::Down);
        assert_eq!(
            app.fee_level,
            xmrtui_core::wallet::FeeLevel::Priority,
            "walking previews the highlighted level"
        );
        press(&ctx, &mut app, KeyCode::Esc);
        assert!(app.fee_picker.is_none());
        assert_eq!(app.fee_level, xmrtui_core::wallet::FeeLevel::Elevated);

        // Choosing closes the picker and returns the level to keep.
        app.open_fee_picker();
        app.fee_picker_move(-1);
        assert_eq!(
            app.take_fee_picker(),
            Some(xmrtui_core::wallet::FeeLevel::Normal)
        );
        assert!(app.fee_picker.is_none());
    }

    #[test]
    fn network_command_opens_a_picker_with_all_three_networks() {
        let ctx = ctx();
        let mut app = App::new();
        app.network_idx = 1;
        type_str(&ctx, &mut app, "/network");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(
            app.network_picker.is_some(),
            "bare /network opens the picker"
        );
        assert!(app.prompt.is_empty(), "the command leaves the prompt");
        let text = draw(&app, 100, 30);
        for net in ["mainnet", "stagenet", "testnet"] {
            assert!(text.contains(net), "{net} missing from the picker:\n{text}");
        }
        assert!(
            text.contains("● stagenet"),
            "the cursor starts on the network in force:\n{text}"
        );
        assert!(
            text.contains("preview · enter apply · esc cancel"),
            "the card names its keys:\n{text}"
        );

        // Walking previews the choice; Esc restores the original network.
        press(&ctx, &mut app, KeyCode::Down);
        assert_eq!(
            app.network_idx, 2,
            "walking previews the highlighted network"
        );
        press(&ctx, &mut app, KeyCode::Esc);
        assert!(app.network_picker.is_none());
        assert_eq!(app.network_idx, 1);

        // Choosing closes the picker and returns the level to keep.
        app.open_network_picker();
        app.network_picker_move(-1);
        assert_eq!(app.take_network_picker(), Some((0, 1)));
        assert!(app.network_picker.is_none());
        assert_eq!(app.network_idx, 0);

        // A named network still switches directly.
        type_str(&ctx, &mut app, "/network testnet");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(app.network_picker.is_none());
        assert_eq!(app.network_idx, 2);
    }
}

/// Live: the ETA on screen has to come from the call chain the app
/// actually runs (`sync_once` → `refresh_view` → chrome), not from a
/// rate assumed elsewhere — a wrong sample site shows a plausible number
/// that is wrong. Run explicitly:
/// `cargo test -p xmrtui-tui -- --ignored live_ --nocapture`.
#[test]
#[ignore]
fn live_scan_reports_a_measured_eta() {
    use std::sync::{Arc, Mutex};
    use std::time::Instant as Clock;
    use xmrtui_core::wallet::{sync_once, FetchLanes, Keys, OpenWallet, FETCH_LANES};

    use crate::{refresh_view, Shared};

    let url = "http://xmr-node.cakewallet.com:18081".to_string();
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let (daemon, tip) = rt.block_on(async {
        use monero_wallet::interface::ProvidesBlockchainMeta;
        let d = monero_simple_request_rpc::SimpleRequestTransport::new(url.clone())
            .await
            .expect("transport");
        let tip = d.latest_block_number().await.expect("tip") as u64;
        (d, tip)
    });
    // A few hundred blocks of history: long enough to measure a speed,
    // short enough to finish inside one test. The scan runs in the
    // app's own batch size, so phases behave as they do live.
    let from = tip.saturating_sub(400);
    let (keys, _) = Keys::generate_mnemonic();
    let wallet = OpenWallet::new(keys, monero_address::Network::Mainnet, from);
    let lanes = rt.block_on(FetchLanes::connect(&url, daemon.clone(), FETCH_LANES - 1));
    let shared = Arc::new(Mutex::new(Shared::default()));
    {
        let mut sh = shared.lock().unwrap();
        sh.tip = tip;
        sh.daemon_url = url.clone();
        sh.daemon = Some(daemon);
        sh.wallet = Some(Arc::new(tokio::sync::Mutex::new(wallet)));
    }

    let mut app = App::new();
    app.unlocked = true;
    let started = Clock::now();
    // Last frame drawn while there was still work left: that is the one
    // a user watching a restore would have read.
    let mut mid: Option<(String, f64, Option<Duration>, u64)> = None;
    for _ in 0..3 {
        let w = shared.lock().unwrap().wallet.clone().unwrap();
        let step = rt
            .block_on(async {
                let mut w = w.lock().await;
                sync_once(&lanes, &mut w, tip, 100).await
            })
            .expect("sync_once");
        refresh_view(&shared, &mut app);
        if !step.complete {
            // Blocks still to scan: the cursor is exclusive.
            let left = (tip + 1).saturating_sub(app.view.scanned);
            mid = Some((
                draw(&app, 100, 24).lines().next().unwrap().to_string(),
                app.view.rate,
                app.view.eta,
                left,
            ));
        }
        // Two batches is enough to have measured a speed; the scan does
        // not have to finish for the readout to be checked.
        if step.complete || mid.as_ref().is_some_and(|m| m.1 > 0.0) {
            break;
        }
    }
    let took = started.elapsed().as_secs_f64();
    let done = app.view.scanned.saturating_sub(from) as f64;
    let out = draw(&app, 100, 24);
    println!("{out}");
    println!(
        "scanned {done:.0} blocks in {took:.1}s → {:.1} blk/s reported as {:.1}",
        done / took,
        app.view.rate
    );
    let (title, rate, eta, left) = mid.expect("the scan finished before any frame was measured");
    println!("mid-scan title: {title}");
    println!("left {left}, rate {rate:.1}, eta {eta:?}");
    assert!(rate > 0.0, "no speed was measured");
    assert!(title.contains("blk/s"), "title: {title:?}");
    assert!(title.contains("eta "), "title: {title:?}");
    // The readout has to agree with the clock, not just look like a
    // number: the same blocks over the same seconds.
    let measured = done / took;
    assert!(
        rate > measured * 0.4 && rate < measured * 2.5,
        "reported {rate:.1} vs measured {measured:.1}"
    );
    let eta = eta.expect("a frame with blocks left needs an ETA");
    let predicted = left as f64 / rate;
    assert!(
        (eta.as_secs_f64() - predicted).abs() <= predicted.max(1.0) * 0.6 + 1.0,
        "eta {eta:?} vs {predicted:.1}s"
    );
}

/// Switching palettes must not leave a glyph on the terminal's default
/// foreground: that is light-on-dark on every dark theme and would be
/// invisible on `paper`. Only spaces may go unstyled — they inherit the
/// desk fill underneath.
/// `/themes` must show the whole list at once — a picker you have to
/// scroll before you can see the choice is not a picker — with the cursor
/// starting on the palette that is actually applied.
#[test]
fn theme_picker_lists_every_theme_and_marks_the_current_one() {
    let _guard = crate::theme::TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let was = crate::theme::palette().name;
    crate::theme::set("ember");
    let mut app = unlocked();
    app.open_theme_picker();
    let text = draw(&app, 100, 30);
    for name in crate::theme::names() {
        assert!(
            text.contains(name),
            "{name} is missing from the picker:\n{text}"
        );
    }
    let marked: Vec<&str> = text
        .lines()
        .filter(|l| l.contains(crate::theme::SEL))
        .collect();
    assert_eq!(marked.len(), 1, "one cursor row:\n{text}");
    assert!(
        marked[0].contains("ember"),
        "cursor on the live theme: {text}"
    );
    crate::theme::set(was);
}

#[test]
fn the_contact_picker_lists_names_and_takes_the_highlighted_one() {
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    app.contacts = vec![
        xmrtui_core::contacts::Contact {
            name: "rent".to_string(),
            address: "44AFFq5kSiGBoZ4NMDwYtN18obc8AemS33DBLWs3H7otXft3XjrpDtQGv7SqSsaBYBb98uNbr2VBBEt7f2wfn3RVGQBEP3A".to_string(),
        },
        xmrtui_core::contacts::Contact {
            name: "alice smith".to_string(),
            address: "42zWsfoYWfh2Fsd5td3WM6g7xJL8xrdiAhhHK6YMxv373gh4z3w936r3cABACqN5ctVyMHWGwv6sagoBjqie3KB386epyCY".to_string(),
        },
    ];
    app.contact_picker = Some(ContactPicker { sel: 1 });
    let text = draw(&app, 100, 30);
    assert!(text.contains("contacts"), "the card is named:\n{text}");
    assert!(text.contains("rent"), "{text}");
    assert!(text.contains("alice smith"), "{text}");
    assert!(
        text.contains("enter fills the destination"),
        "the send hint says what enter does:\n{text}"
    );
    let picked = app.take_contact_picker().expect("highlighted row");
    assert_eq!(picked.name, "alice smith", "enter takes the highlight");
    assert!(
        app.contact_picker.is_none(),
        "the picker closes on a choice"
    );
}

#[test]
fn an_empty_contact_picker_says_how_to_add_one() {
    let mut app = unlocked();
    app.set_pane(Pane::Receive);
    app.contact_picker = Some(ContactPicker { sel: 0 });
    let text = draw(&app, 100, 30);
    assert!(text.contains("no contacts"), "{text}");
    assert!(text.contains("press a to add a contact"), "{text}");
    assert!(app.take_contact_picker().is_none(), "nothing to pick");
}

#[test]
fn the_contact_form_takes_a_name_and_an_address() {
    let mut app = unlocked();
    app.set_pane(Pane::Receive);
    app.contact_picker = Some(ContactPicker { sel: 0 });
    app.contact_add = Some(ContactForm {
        name: "alice".to_string(),
        addr: "42zWsfoYWfh2Fsd5td3WM6g7xJL8xrdiAhhHK6YMxv373gh4z3w936r3cABACqN5ctVyMHWGwv6sagoBjqie3KB386epyCY".to_string(),
    });
    app.focus = Some(Focus::ContactName);
    let (text, cursor) = draw_with_cursor(&app, 100, 30);
    assert!(text.contains("contacts"), "the card is named:\n{text}");
    assert!(text.contains("name"), "the name field is labelled:\n{text}");
    assert!(
        text.contains("address"),
        "the address field is labelled:\n{text}"
    );
    assert!(text.contains("alice"), "the typed name is shown:\n{text}");
    assert!(cursor.is_some(), "the focused field has a caret");
}

#[test]
fn every_palette_paints_every_glyph() {
    let _guard = crate::theme::TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let was = crate::theme::palette().name;
    let panes = [
        Pane::Balance,
        Pane::Send,
        Pane::Receive,
        Pane::Swap,
        Pane::Node,
        Pane::Local,
        Pane::Debug,
    ];
    for name in crate::theme::names().collect::<Vec<_>>() {
        crate::theme::set(name);
        for pane in panes {
            let mut app = unlocked();
            app.set_pane(pane);
            let mut term = Terminal::new(TestBackend::new(100, 30)).expect("terminal");
            term.draw(|f| app.draw(f)).expect("draw");
            let buf = term.backend().buffer();
            for y in 0..buf.area().height {
                for x in 0..buf.area().width {
                    let cell = &buf[(x, y)];
                    if cell.symbol().trim().is_empty() {
                        continue;
                    }
                    assert_ne!(
                        cell.fg,
                        Color::Reset,
                        "{name} {pane:?}: ({x},{y}) {:?} has no colour",
                        cell.symbol()
                    );
                }
            }
        }
    }
    crate::theme::set(was);
}

fn halfblocks_fixture(w: u16, h: u16) -> crate::tui::Halfblocks {
    crate::tui::Halfblocks {
        width: w,
        height: h,
        cells: vec![([0xF2, 0x68, 0x22], [0x1A, 0x1B, 0x1E]); usize::from(w) * usize::from(h)],
    }
}

#[test]
fn halfblocks_paint_top_and_bottom_pixels_clipped_to_the_area() {
    let mark = crate::tui::Halfblocks {
        width: 3,
        height: 2,
        cells: (0u8..6).map(|i| ([i, 0, 0], [0, i, 0])).collect(),
    };
    let mut buf = Buffer::empty(ratatui::layout::Rect::new(0, 0, 4, 4));
    ratatui::widgets::Widget::render(&mark, ratatui::layout::Rect::new(1, 1, 2, 3), &mut buf);
    assert_eq!(buf[(1, 1)].symbol(), "▀");
    assert_eq!(buf[(1, 1)].fg, Color::Rgb(0, 0, 0));
    assert_eq!(buf[(2, 2)].fg, Color::Rgb(4, 0, 0));
    assert_eq!(buf[(2, 2)].bg, Color::Rgb(0, 4, 0));
    assert_eq!(buf[(3, 1)].symbol(), " ", "the third column is clipped");
    assert_eq!(buf[(1, 3)].symbol(), " ", "nothing below the mark");
}

/// Termux on a phone in portrait opens around 42-48 columns by 24 rows.
/// The lock screen, the form with its mark, and every pane must draw there.
#[test]
fn termux_phone_sizes_draw_the_unlock_screen_and_every_pane() {
    let with_marks = |mut app: App| {
        app.logo = Some(halfblocks_fixture(crate::tui::LOGO_W, crate::tui::LOGO_H));
        app.logo_sm = Some(halfblocks_fixture(
            crate::tui::LOGO_SM_W,
            crate::tui::LOGO_SM_H,
        ));
        app
    };
    let mut states: Vec<(String, App)> = vec![("welcome".into(), with_marks(App::new()))];
    let mut form = with_marks(App::new());
    form.form_open = true;
    states.push(("unlock form".into(), form));
    for (_, _, pane) in crate::tui::tab_spec(crate::i18n::Lang::En) {
        let mut app = with_marks(unlocked());
        app.set_pane(pane);
        states.push((format!("{pane:?}"), app));
    }
    let mut debug = with_marks(unlocked());
    debug.set_pane(Pane::Debug);
    states.push(("Debug".into(), debug));
    for (w, h) in [(42, 24), (48, 24)] {
        for (name, app) in &states {
            let out = draw(app, w, h);
            assert!(!out.trim().is_empty(), "{name} at {w}x{h} drew nothing");
        }
    }
}

/// Every pane, list and card at every terminal size, including windows far
/// smaller than anything a person would use. A draw that computes a row
/// past the buffer panics inside ratatui, and a resize does not wait for a
/// convenient window, so a crash here is a crash while resizing. The sizes
/// cluster around the thresholds the layouts branch on — 28/30 columns, the
/// 21-row card inside a 25-row terminal, 5 rows for a list — so both sides
/// of every branch are drawn.
#[test]
fn every_pane_and_card_draws_at_every_size() {
    // Every width and height a layout branches on. The two axes are
    // probed separately — each width at a few heights and each height at a
    // few widths — instead of the full cross product, which spent most of
    // its frames re-drawing layouts the same branches had already covered.
    const WIDTHS: [u16; 18] = [
        1, 5, 8, 12, 16, 20, 24, 28, 30, 32, 36, 40, 48, 60, 80, 100, 120, 144,
    ];
    const HEIGHTS: [u16; 17] = [1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 18, 21, 24, 25, 30, 40];
    // 1 and 7 rows are degenerate and cramped; 25 is the common full
    // screen (a 21-row card inside it) and 40 has room for a QR. 1, 30 and
    // 144 columns are a broken window, a narrow one, and a wide one.
    const PROBE_H: [u16; 4] = [1, 7, 25, 40];
    const PROBE_W: [u16; 4] = [1, 30, 80, 144];
    let mut sizes: Vec<(u16, u16)> = Vec::new();
    for &w in &WIDTHS {
        for &h in &PROBE_H {
            sizes.push((w, h));
        }
    }
    for &h in &HEIGHTS {
        for &w in &PROBE_W {
            sizes.push((w, h));
        }
    }
    sizes.sort_unstable();
    sizes.dedup();
    const ADDR: &str = "42zWsfoYWfh2Fsd5td3WM6g7xJL8xrdiAhhHK6YMxv373gh4z3w936r3cABACqN5ctVyMHWGwv6sagoBjqie3KB386epyCY";

    let mut states: Vec<(String, App)> = Vec::new();

    // Lock screen, the unlock form, and the node pane reachable from it.
    states.push(("welcome".into(), App::new()));
    let mut open_form = App::new();
    open_form.form_open = true;
    states.push(("unlock form".into(), open_form));
    let mut locked_nodes = App::new();
    locked_nodes.lock_pane = Some(Pane::Node);
    states.push(("locked nodes".into(), locked_nodes));

    // Every dashboard pane, with the state each one branches on.
    let mut balance = unlocked();
    balance.set_pane(Pane::Balance);
    states.push(("balance".into(), balance));
    let mut tx = unlocked();
    tx.set_pane(Pane::Balance);
    tx.show_tx = true;
    states.push(("transaction detail".into(), tx));

    let mut send = unlocked();
    send.set_pane(Pane::Send);
    send.s_addr = ADDR.to_string();
    send.s_amount = "1.5".to_string();
    states.push(("send form".into(), send));
    let mut batch = unlocked();
    batch.set_pane(Pane::Send);
    batch.open_multi_send();
    for (i, row) in batch.s_rows.iter_mut().enumerate() {
        row.addr = ADDR.to_string();
        row.amount = format!("{}.5", i + 1);
    }
    states.push(("send batch".into(), batch));
    let mut sweeping = unlocked();
    sweeping.set_pane(Pane::Send);
    sweeping.sweeping = true;
    states.push(("send sweep".into(), sweeping));

    let mut receive = unlocked();
    receive.set_pane(Pane::Receive);
    receive.view.receive_address = ADDR.to_string();
    receive.view.known = 3;
    receive.view.issued = 2;
    receive.recv_amount = Some(250_000_000_000);
    states.push(("receive".into(), receive));
    let mut stealth = unlocked();
    stealth.set_pane(Pane::Receive);
    stealth.stealth = true;
    states.push(("receive stealth".into(), stealth));

    let mut swap = unlocked();
    swap.set_pane(Pane::Swap);
    states.push(("swap form".into(), swap));
    let mut quotes = unlocked();
    quotes.set_pane(Pane::Swap);
    quotes.swap.from = "xmr".to_string();
    quotes.swap.to = "btc".to_string();
    quotes.swap.amount = "0.5".to_string();
    quotes.swap.rate = Some(xmrtui_core::swap::Rate {
        rail: xmrtui_core::swap::Rail::CypherGoat,
        rate_mode: xmrtui_core::swap::RateMode::Floating,
        trade_id: "est".to_string(),
        min_from: 0.0,
        amount_from: 0.5,
        amount_to: 0.0035,
        provider: "Bitania".to_string(),
        quotes: (0..6)
            .map(|i| xmrtui_core::swap::Quote {
                provider: format!("Partner {i}"),
                amount_to: 0.0035,
                kyc_level: i % 3,
            })
            .collect(),
    });
    states.push(("swap quotes".into(), quotes));
    let mut trade = unlocked();
    trade.set_pane(Pane::Swap);
    trade.swap.trade = Some(a_trade());
    states.push(("swap trade".into(), trade));

    let mut node = unlocked();
    node.set_pane(Pane::Node);
    states.push(("nodes".into(), node));
    let mut local = unlocked();
    local.set_pane(Pane::Local);
    states.push(("local node".into(), local));
    let mut local_syncing = unlocked();
    local_syncing.set_pane(Pane::Local);
    local_syncing.local_running = true;
    local_syncing.local_tip = Some(1_250_000);
    local_syncing.local_up = Some(Duration::from_secs(9_000));
    local_syncing.daemon.height = 5_000_000;
    states.push(("local node syncing".into(), local_syncing));
    let mut outputs = unlocked();
    outputs.set_pane(Pane::Outputs);
    states.push(("outputs".into(), outputs));
    let mut debug = unlocked();
    debug.set_pane(Pane::Debug);
    states.push(("debug".into(), debug));

    // The modal lists and cards, each in its own state.
    let mut help = unlocked();
    help.show_help = true;
    states.push(("help".into(), help));
    let mut commands = unlocked();
    commands.prompt = "/".to_string();
    states.push(("commands".into(), commands));
    let mut themes = unlocked();
    themes.open_theme_picker();
    states.push(("theme picker".into(), themes));
    let mut fee = unlocked();
    fee.open_fee_picker();
    states.push(("fee picker".into(), fee));
    let mut network_picker = App::new();
    network_picker.open_network_picker();
    states.push(("network picker".into(), network_picker));
    let mut fiat = unlocked();
    fiat.open_fiat_picker(Some("usd"));
    states.push(("fiat picker".into(), fiat));
    let mut contact = unlocked();
    contact.set_pane(Pane::Send);
    contact.contacts = vec![xmrtui_core::contacts::Contact {
        name: "rent".to_string(),
        address: ADDR.to_string(),
    }];
    contact.contact_picker = Some(ContactPicker { sel: 0 });
    states.push(("contact picker".into(), contact));
    let mut assets = unlocked();
    assets.set_pane(Pane::Swap);
    assets.open_asset_picker(crate::tui::SwapSide::Sell);
    states.push(("asset picker".into(), assets));
    let mut payout = unlocked();
    payout.set_pane(Pane::Swap);
    payout.swap.to = "xmr".to_string();
    payout.view.known = 2;
    payout.open_payout_picker();
    states.push(("payout picker".into(), payout));
    let mut request = unlocked();
    request.view.receive_address = ADDR.to_string();
    request.open_request_card(Some("0.25"));
    states.push(("request card".into(), request));
    let mut donate = unlocked();
    donate.open_donate_card(Some("0.1"));
    states.push(("donate card".into(), donate));
    let mut add_node = unlocked();
    add_node.set_pane(Pane::Node);
    add_node.open_add_node();
    {
        let card = add_node.add_node.as_mut().expect("add node");
        card.url = "https://node.example:18089".to_string();
        card.user = "alice".to_string();
        card.password = Zeroizing::new("s3cret".to_string());
    }
    states.push(("add node card".into(), add_node));
    let mut add_node_note = unlocked();
    add_node_note.set_pane(Pane::Node);
    add_node_note.open_add_node();
    add_node_note.note(crate::theme::Severity::Err, "enter a node host or URL");
    states.push(("add node error".into(), add_node_note));
    let mut password = unlocked();
    password.open_password_change();
    states.push(("password card".into(), password));
    let mut seed = unlocked();
    seed.open_seed_card();
    states.push(("seed ask".into(), seed));
    let mut words = unlocked();
    words.open_seed_card();
    words.show_seed(Zeroizing::new(
        (1..=25)
            .map(|i| format!("word{i}"))
            .collect::<Vec<_>>()
            .join(" "),
    ));
    states.push(("seed words".into(), words));
    let mut backup = unlocked();
    backup.pending_backup = Some(Zeroizing::new(
        (1..=25)
            .map(|i| format!("word{i}"))
            .collect::<Vec<_>>()
            .join(" "),
    ));
    states.push(("backup gate".into(), backup));

    for (what, app) in &states {
        for &(w, h) in &sizes {
            let frame = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut term = Terminal::new(TestBackend::new(w, h)).expect("terminal");
                term.draw(|f| app.draw(f)).map(|_| ())
            }));
            match frame {
                Ok(Ok(())) => {}
                Ok(Err(e)) => panic!("{what} failed at {w}x{h}: {e}"),
                Err(p) => {
                    let why = p
                        .downcast_ref::<String>()
                        .map(String::as_str)
                        .or_else(|| p.downcast_ref::<&str>().copied())
                        .unwrap_or("non-string panic");
                    panic!("{what} panicked at {w}x{h}: {why}");
                }
            }
        }
    }
}

#[test]
fn the_tab_row_puts_local_at_7_and_miner_at_8_in_every_language() {
    let app = unlocked();
    for &lang in crate::i18n::ALL {
        let mut term = Terminal::new(TestBackend::new(120, 1)).expect("terminal");
        term.draw(|f| app.draw_tabs_for(f, f.area(), lang))
            .expect("draw");
        // A CJK glyph fills two cells and the frame pads the second one
        // with a space, so compare with the padding removed.
        let row: String = buffer_text(term.backend().buffer())
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let local = format!("7{}", crate::i18n::t_for(lang, "tab.local"));
        let miner = format!("8{}", crate::i18n::t_for(lang, "tab.miner"));
        let at_local = row.find(&local);
        let at_miner = row.find(&miner);
        assert!(at_local.is_some(), "{lang:?}: {row}");
        assert!(at_miner.is_some(), "{lang:?}: {row}");
        assert!(at_local < at_miner, "{lang:?}: {row}");
    }
}

#[test]
fn the_tab_row_is_hidden_when_a_tab_would_not_fit() {
    let app = unlocked();
    let need = crate::tui::tabs_width(crate::i18n::current());
    let flat = |s: String| -> String { s.chars().filter(|c| !c.is_whitespace()).collect() };
    let full = flat(draw(&app, need, 30));
    assert!(full.contains("1Wallet"), "{full}");
    assert!(full.contains("8Miner"), "{full}");
    let short = flat(draw(&app, need - 1, 30));
    assert!(!short.contains("1Wallet"), "{short}");
    assert!(!short.contains("8Miner"), "{short}");
}

// --- review findings regression tests ------------------------------------

const REVIEW_TEST_ADDR: &str = "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQ2rS4tU6vW9xY";

/// C2: Locking the wallet must clear `/keys` and every other overlay plus
/// transient state (`out_picked`, `paid`, `paid_row`, `notify_paid`), and
/// `draw()` must never render wallet-scoped overlays while locked.
#[test]
fn lock_clears_keys_card_and_overlays_never_render_over_lock_screen() {
    let mut app = unlocked();
    let secret_view = "aa".repeat(32);
    let secret_spend = "bb".repeat(32);
    app.keys_card = Some(crate::tui::KeysCard {
        address: REVIEW_TEST_ADDR.to_string(),
        view_hex: Zeroizing::new(secret_view.clone()),
        spend_hex: Some(Zeroizing::new(secret_spend.clone())),
    });
    app.open_delete_account_card(1, Some("savings".into()));
    app.account_picker = Some(crate::tui::AccountPicker {
        sel: 0,
        rows: vec![crate::tui::AccountRow {
            index: 0,
            label: Some("primary".into()),
            balance: 1_000_000_000_000,
        }],
    });
    app.out_picked.insert([0x42; 32]);
    app.paid = Some((500_000_000_000, std::time::Instant::now()));
    app.paid_row = Some("deadbeef".into());
    app.notify_paid = Some(500_000_000_000);

    app.lock(Some("main".into()));
    assert!(!app.unlocked);
    assert!(app.keys_card.is_none());
    assert!(app.keys_auth.is_none());
    assert!(app.delete_account_card.is_none());
    assert!(app.account_picker.is_none());
    assert!(app.out_picked.is_empty());
    assert!(app.paid.is_none());
    assert!(app.paid_row.is_none());
    assert!(app.notify_paid.is_none());

    let locked_frame = draw(&app, 100, 30);
    assert!(!locked_frame.contains(&secret_view), "{locked_frame}");
    assert!(!locked_frame.contains(&secret_spend), "{locked_frame}");

    // Defense in depth: even if a wallet-scoped overlay is attached while
    // locked, `draw()` and `active_overlay()` must refuse to expose it.
    app.keys_card = Some(crate::tui::KeysCard {
        address: REVIEW_TEST_ADDR.to_string(),
        view_hex: Zeroizing::new(secret_view.clone()),
        spend_hex: Some(Zeroizing::new(secret_spend.clone())),
    });
    assert!(app.active_overlay().is_none());
    let guarded = draw(&app, 100, 30);
    assert!(
        !guarded.contains(&secret_view) && !guarded.contains(&secret_spend),
        "keys_card must never render while locked:\n{guarded}"
    );
}

/// C3: `/keys` prompts for the file password first and reveals private keys
/// only after `check_password_path` succeeds.
#[test]
fn keys_command_requires_password_before_revealing_keys() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let dir = std::env::temp_dir().join(format!(
        "xmrtui-keys-auth-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let wallet_file = dir.join("test.xmrw");
    let keys = xmrtui_core::wallet::Keys::generate_mnemonic().0;
    let expected_view = keys.view_hex();
    let expected_spend = keys.spend_hex();
    let mut w =
        xmrtui_core::wallet::OpenWallet::new(keys.clone(), monero_address::Network::Mainnet, 0);
    w.file = wallet_file.clone();
    w.password = Zeroizing::new("correct-horse-battery".to_string());
    xmrtui_core::wallet::save(&w).expect("save wallet");

    let ctx = crate::Ctx {
        rt: tokio::runtime::Runtime::new().unwrap(),
        shared: std::sync::Arc::new(std::sync::Mutex::new(crate::Shared::default())),
        stop: crate::Stop::new(),
        price_wake: std::sync::Arc::new(tokio::sync::Notify::new()),
        local_on_open: std::sync::atomic::AtomicBool::new(false),
        local_off: true,
    };
    {
        let mut sh = ctx.shared.lock().unwrap();
        sh.wallet_identity = Some(crate::WalletIdentity {
            file: wallet_file.clone(),
            keys,
            network: monero_address::Network::Mainnet,
        });
        sh.wallet = Some(std::sync::Arc::new(tokio::sync::Mutex::new(w)));
    }
    let mut app = unlocked();

    // Run `/keys`: must open the password prompt, NOT reveal keys immediately.
    crate::export_keys_cmd(&ctx, &mut app);
    assert!(app.keys_auth.is_some(), "keys password prompt opened");
    assert!(app.keys_card.is_none(), "keys not yet revealed");
    assert_eq!(app.focus, Some(Focus::KeysPassword));
    let prompt_frame = draw(&app, 100, 30);
    assert!(
        prompt_frame.contains("password")
            && !prompt_frame.contains(expected_view.as_str())
            && !prompt_frame.contains(expected_spend.as_str()),
        "prompt must hide private keys:\n{prompt_frame}"
    );

    // Wrong password must NOT reveal keys.
    for c in "wrong-password".chars() {
        crate::handle_key(&ctx, &mut app, KeyCode::Char(c), KeyModifiers::NONE);
    }
    crate::handle_key(&ctx, &mut app, KeyCode::Enter, KeyModifiers::NONE);
    for _ in 0..100 {
        crate::refresh_view(&ctx.shared, &mut app);
        if app
            .note_get()
            .is_some_and(|(_, m)| m.contains("not the file password"))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        app.keys_card.is_none(),
        "wrong password must not reveal keys"
    );
    assert!(
        app.note_get()
            .is_some_and(|(_, m)| m.contains("not the file password")),
        "wrong password reports error"
    );

    // Clear and enter the right password: keys reveal after verification.
    if let Some(auth) = app.keys_auth.as_mut() {
        zeroize::Zeroize::zeroize(&mut *auth.password);
    }
    for c in "correct-horse-battery".chars() {
        crate::handle_key(&ctx, &mut app, KeyCode::Char(c), KeyModifiers::NONE);
    }
    crate::handle_key(&ctx, &mut app, KeyCode::Enter, KeyModifiers::NONE);
    for _ in 0..100 {
        crate::refresh_view(&ctx.shared, &mut app);
        if app.keys_card.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(app.keys_card.is_some(), "valid password reveals keys card");
    assert!(app.keys_auth.is_none(), "password prompt cleared on reveal");
    let revealed = draw(&app, 100, 30);
    assert!(
        revealed.contains(&expected_view[..40]) && revealed.contains(&expected_spend[..40]),
        "revealed card shows view and spend keys:\n{revealed}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// H13: Stealth mode must redact sensitive data across all 8 audited panes
/// (`draw_tx`, `draw_swap`, `draw_send`, `draw_account_picker`, `draw_miner`,
/// `draw_request`, `draw_outputs`, `draw_debug`).
#[test]
fn stealth_mode_masks_all_eight_audited_panes() {
    use crate::tui::{AccountPicker, AccountRow, HistoryRow, OutputRow, SendConfirm};

    // 1. draw_tx
    let mut tx_app = unlocked();
    tx_app.stealth = true;
    tx_app.show_tx = true;
    tx_app.view.history = vec![HistoryRow {
        kind: '-',
        amount: 2_500_000_000_000,
        height: 3_100_000,
        time: 1_700_000_000,
        tx_hash: "aa".repeat(32),
        label: "sent to secret-merchant".into(),
        note: Some("rent for apartment 4B".into()),
        fee: Some(40_000_000),
        tx_key: Some("cc".repeat(32)),
        subaddress: Some((0, 1)),
        sub_name: Some("payroll".into()),
        fiat: Some("$420.00".into()),
        fiat_value: Some(420.0),
        raw: None,
    }];
    let out = draw(&tx_app, 100, 40);
    for leaked in [
        "secret-merchant",
        "rent for apartment 4B",
        "payroll",
        &"cc".repeat(16),
        "$420.00",
    ] {
        assert!(!out.contains(leaked), "draw_tx leaked {leaked:?}:\n{out}");
    }

    // 2. draw_swap (live trade + quotes + suppressed QR)
    let mut swap_app = unlocked();
    swap_app.stealth = true;
    swap_app.set_pane(Pane::Swap);
    swap_app.swap.from = "btc".into();
    swap_app.swap.to = "xmr".into();
    swap_app.swap.amount = "1.2345".into();
    swap_app.swap.payout_addr = REVIEW_TEST_ADDR.into();
    swap_app.swap.trade = Some(xmrtui_core::swap::Trade {
        trade_id: "tr-123".into(),
        rail: xmrtui_core::swap::Rail::CypherGoat,
        rate_mode: xmrtui_core::swap::RateMode::Floating,
        provider: "exch".into(),
        ticker_from: "btc".into(),
        ticker_to: "xmr".into(),
        amount_from: 1.2345,
        amount_to: 98.7654,
        deposit_addr: "bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh".into(),
        deposit_memo: "secret-memo-999".into(),
        payout_addr: REVIEW_TEST_ADDR.into(),
        status: xmrtui_core::swap::TradeStatus::Waiting,
    });
    let out = draw(&swap_app, 110, 40);
    for leaked in [
        "1.2345",
        "98.7654",
        "bc1qxy2kgd",
        "secret-memo-999",
        &REVIEW_TEST_ADDR[..16],
        "▄",
        "▀",
    ] {
        assert!(!out.contains(leaked), "draw_swap leaked {leaked:?}:\n{out}");
    }

    // 3. draw_send (form unlocked/picked + SendConfirm review)
    let mut send_app = unlocked();
    send_app.stealth = true;
    send_app.set_pane(Pane::Send);
    send_app.view.unlocked = 7_654_000_000_000;
    send_app.view.outputs = vec![OutputRow {
        key_image: [1u8; 32],
        amount: 3_210_000_000_000,
        height: 3_000_000,
        subaddress: None,
        label: String::new(),
        frozen: false,
    }];
    send_app.out_picked.insert([1u8; 32]);
    let out = draw(&send_app, 100, 35);
    assert!(!out.contains("7.654"), "draw_send leaked unlocked:\n{out}");
    assert!(!out.contains("3.21"), "draw_send leaked picked:\n{out}");

    send_app.send_confirm = Some(SendConfirm {
        request: vec![(REVIEW_TEST_ADDR.into(), "1.5".into())],
        recipients: vec![(REVIEW_TEST_ADDR.into(), 1_500_000_000_000)],
        total: 1_500_000_000_000,
        inputs_sum: 3_210_000_000_000,
        n_inputs: 1,
        fee: 30_000_000,
        change: 1_709_970_000_000,
        priority: xmrtui_core::wallet::FeeLevel::Normal,
        sweep: false,
        sweep_tx: None,
        sweep_below: None,
        picked_inputs: 1,
        source: xmrtui_core::wallet::SendSource::Aggregate,
    });
    let out = draw(&send_app, 100, 35);
    for leaked in [
        &REVIEW_TEST_ADDR[..16],
        "1.5 XMR",
        "3.21 XMR",
        "1.70997",
        "0.00003",
    ] {
        assert!(
            !out.contains(leaked),
            "SendConfirm leaked {leaked:?}:\n{out}"
        );
    }

    // 4. draw_account_picker
    let mut acct_app = unlocked();
    acct_app.stealth = true;
    acct_app.account_picker = Some(AccountPicker {
        sel: 0,
        rows: vec![AccountRow {
            index: 0,
            label: Some("primary".into()),
            balance: 12_345_000_000_000,
        }],
    });
    let out = draw(&acct_app, 100, 30);
    assert!(
        !out.contains("12.345"),
        "draw_account_picker leaked balance:\n{out}"
    );

    // 5. draw_miner
    let mut miner_app = unlocked();
    miner_app.stealth = true;
    miner_app.set_pane(Pane::Miner);
    let out = draw(&miner_app, 100, 30);
    assert!(
        !out.contains(&REVIEW_TEST_ADDR[..16]),
        "draw_miner leaked payout address:\n{out}"
    );

    // 6. draw_request
    let mut req_app = unlocked();
    req_app.stealth = true;
    req_app.open_request_card(Some("4.321"));
    let out = draw(&req_app, 100, 30);
    assert!(
        !out.contains("4.321 XMR"),
        "draw_request leaked asks-for amount:\n{out}"
    );

    // 7. draw_outputs
    let mut out_app = unlocked();
    out_app.stealth = true;
    out_app.set_pane(Pane::Outputs);
    out_app.view.labels.insert((0, 1), "secret-sub".into());
    out_app.view.outputs = vec![OutputRow {
        key_image: [2u8; 32],
        amount: 9_876_000_000_000,
        height: 3_000_001,
        subaddress: Some((0, 1)),
        label: "salary-october".into(),
        frozen: false,
    }];
    let out = draw(&out_app, 100, 30);
    for leaked in ["salary-october", "secret-sub", "9.876"] {
        assert!(
            !out.contains(leaked),
            "draw_outputs leaked {leaked:?}:\n{out}"
        );
    }

    // 8. draw_debug
    let mut dbg_app = unlocked();
    dbg_app.stealth = true;
    dbg_app.set_pane(Pane::Debug);
    dbg_app.flash(
        crate::theme::Severity::Info,
        "sent 9.99 XMR to secret-recipient",
    );
    let out = draw(&dbg_app, 100, 30);
    assert!(
        !out.contains("secret-recipient"),
        "draw_debug leaked log in stealth mode:\n{out}"
    );
    assert!(
        out.contains("log hidden in stealth mode"),
        "draw_debug notes hidden log:\n{out}"
    );
}

/// H18: Backtick in `Focus::SPassword` must type into the password buffer
/// instead of toggling the debug drawer.
#[test]
fn backtick_in_send_password_types_character_instead_of_toggling_debug_drawer() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let ctx = crate::Ctx {
        rt: tokio::runtime::Runtime::new().unwrap(),
        shared: std::sync::Arc::new(std::sync::Mutex::new(crate::Shared::default())),
        stop: crate::Stop::new(),
        price_wake: std::sync::Arc::new(tokio::sync::Notify::new()),
        local_on_open: std::sync::atomic::AtomicBool::new(false),
        local_off: true,
    };
    let mut app = unlocked();
    app.set_pane(Pane::Send);
    app.focus = Some(Focus::SPassword);
    assert!(!app.debug_drawer);
    crate::handle_key(&ctx, &mut app, KeyCode::Char('`'), KeyModifiers::NONE);
    assert_eq!(app.s_password.as_str(), "`");
    assert!(
        !app.debug_drawer,
        "backtick in focused password field must not open debug drawer"
    );
}

/// H16: Explorer launch is refused when `tor::Mode::Only` is active.
#[test]
fn open_explorer_refuses_in_tor_only_mode() {
    let ctx = crate::Ctx {
        rt: tokio::runtime::Runtime::new().unwrap(),
        shared: std::sync::Arc::new(std::sync::Mutex::new(crate::Shared::default())),
        stop: crate::Stop::new(),
        price_wake: std::sync::Arc::new(tokio::sync::Notify::new()),
        local_on_open: std::sync::atomic::AtomicBool::new(false),
        local_off: true,
    };
    let mut app = unlocked();
    app.tor = xmrtui_core::tor::Mode::Only;
    app.view.history = vec![crate::tui::HistoryRow {
        kind: '+',
        amount: 1_000_000_000_000,
        height: 100,
        time: 1_700_000_000,
        tx_hash: "ab".repeat(32),
        label: "received".into(),
        note: None,
        fee: None,
        tx_key: None,
        subaddress: None,
        sub_name: None,
        fiat: None,
        fiat_value: None,
        raw: None,
    }];
    app.show_tx = true;
    crate::open_explorer(&ctx, &app);
    let sh = ctx.shared.lock().unwrap();
    assert!(
        sh.notice.contains("tor only"),
        "expected tor-only refusal toast, got: {:?}",
        sh.notice
    );
}

/// H14: `release_wallet` bumps generation, stops `miner_control`, and clears
/// transient fields (`paid`, `sent`, `send_error`, `resolved_openalias`).
#[test]
fn release_wallet_bumps_gen_stops_miner_and_clears_transients() {
    let ctx = crate::Ctx {
        rt: tokio::runtime::Runtime::new().unwrap(),
        shared: std::sync::Arc::new(std::sync::Mutex::new(crate::Shared::default())),
        stop: crate::Stop::new(),
        price_wake: std::sync::Arc::new(tokio::sync::Notify::new()),
        local_on_open: std::sync::atomic::AtomicBool::new(false),
        local_off: true,
    };
    let ctl = std::sync::Arc::new(xmrtui_core::miner::Control::new());
    let gen_before;
    {
        let mut sh = ctx.shared.lock().unwrap();
        gen_before = sh.gen;
        sh.miner_control = Some(std::sync::Arc::clone(&ctl));
        sh.miner_running = true;
        sh.paid = Some((123, std::time::Instant::now()));
        sh.sent = true;
        sh.send_error = Some("stale err".into());
        sh.resolved_openalias = Some(crate::ResolvedOpenAlias {
            alias: "alice.org".into(),
            row: None,
            address: REVIEW_TEST_ADDR.into(),
            msg: "ok".into(),
        });
    }
    let _ = crate::release_wallet(&ctx, true);
    assert!(ctl.stopped(), "release_wallet stops active miner");
    let sh = ctx.shared.lock().unwrap();
    assert!(sh.gen > gen_before, "release_wallet bumps generation");
    assert!(!sh.miner_running);
    assert!(sh.paid.is_none());
    assert!(!sh.sent);
    assert!(sh.send_error.is_none());
    assert!(sh.resolved_openalias.is_none());
}

/// M18: UTF-8 multi-byte host names and narrow stealth address chunks must
/// never panic or emit broken UTF-8 replacement characters (`\u{FFFD}`).
#[test]
fn utf8_host_and_narrow_stealth_chunks_do_not_panic_or_corrupt_glyphs() {
    let mut app = unlocked();
    app.stealth = true;
    app.set_pane(Pane::Receive);
    let narrow_recv = draw(&app, 40, 24);
    assert!(
        !narrow_recv.contains('\u{FFFD}'),
        "narrow stealth receive must not split bullet glyph:\n{narrow_recv}"
    );
    app.open_request_card(Some("1"));
    let narrow_req = draw(&app, 40, 24);
    assert!(
        !narrow_req.contains('\u{FFFD}'),
        "narrow stealth request must not split bullet glyph:\n{narrow_req}"
    );
    app.cancel_request_card();
    // Long multi-byte node host in Node pane exercises `host_text`.
    app.set_pane(Pane::Node);
    app.node_url = format!("http://{}.example.org:18081", "ñ".repeat(30));
    let node_frame = draw(&app, 100, 30);
    assert!(!node_frame.contains('\u{FFFD}'), "{node_frame}");
}

/// M22 + H9 + L10 + L11: `draw_miner` shows primary address, `miner_toggle`
/// allows pool mining without a daemon, `App::close` & `select_send_source`
/// clear `s_password`/`send_confirm`, cursor stays in bounds on long input,
/// empty fiat picker shows `0/0`, and `resolved_openalias` ignores stale edits.
#[test]
fn miner_openalias_cursor_and_empty_fiat_regressions() {
    // draw_miner uses primary view.address, not subaddress shown on receive
    let mut app = unlocked();
    app.view.receive_address =
        "888tNkZrPN6JsEgekjMnABU4TBzc2Dt29EPAvkRxbANsAnjyPbb3iQ1YBRk1UXcdRsiKc9dhwMVgN5S9cQUiyoogDavup3H"
            .into();
    app.set_pane(Pane::Miner);
    let miner_out = draw(&app, 110, 30);
    assert!(
        miner_out.contains(&REVIEW_TEST_ADDR[..16]),
        "miner pane shows primary address:\n{miner_out}"
    );
    assert!(
        !miner_out.contains("888tNkZrPN6JsEge"),
        "miner pane must not show subaddress:\n{miner_out}"
    );

    // H9: select_send_source and close() zeroize s_password & drop send_confirm
    let mut send_app = unlocked();
    send_app.set_pane(Pane::Send);
    send_app.s_password = Zeroizing::new("super-secret".into());
    send_app.send_confirm = Some(crate::tui::SendConfirm {
        request: vec![],
        recipients: vec![],
        total: 1,
        inputs_sum: 2,
        n_inputs: 1,
        fee: 1,
        change: 0,
        priority: xmrtui_core::wallet::FeeLevel::Normal,
        sweep: false,
        sweep_tx: None,
        sweep_below: None,
        picked_inputs: 0,
        source: xmrtui_core::wallet::SendSource::Aggregate,
    });
    send_app.select_send_source(0);
    assert!(send_app.s_password.is_empty());
    assert!(send_app.send_confirm.is_none());

    send_app.s_password = Zeroizing::new("another-secret".into());
    assert!(send_app.close());
    assert!(send_app.s_password.is_empty());

    // L10: cursor X stays within card bounds on long scrolled input
    let mut cur_app = unlocked();
    cur_app.set_pane(Pane::Send);
    cur_app.focus = Some(Focus::SAddr);
    cur_app.s_addr = "4".repeat(120);
    let (_, pos) = draw_with_cursor(&cur_app, 60, 24);
    let pos = pos.expect("focused field cursor");
    assert!(pos.x < 60, "cursor x {} must stay within width 60", pos.x);

    // L11: empty fiat picker shows 0/0 instead of 1/0
    let mut fiat_app = unlocked();
    fiat_app.open_fiat_picker(Some("usd"));
    for c in "zzzznotacurrency".chars() {
        fiat_app.fiat_picker_type(c);
    }
    let fiat_out = draw(&fiat_app, 100, 30);
    assert!(
        fiat_out.contains("0/0"),
        "empty fiat picker must show 0/0:\n{fiat_out}"
    );
    assert!(!fiat_out.contains("1/0"), "must not show 1/0:\n{fiat_out}");

    // M22: resolved_openalias ignores stale reply when user edited s_addr
    let ctx = crate::Ctx {
        rt: tokio::runtime::Runtime::new().unwrap(),
        shared: std::sync::Arc::new(std::sync::Mutex::new(crate::Shared::default())),
        stop: crate::Stop::new(),
        price_wake: std::sync::Arc::new(tokio::sync::Notify::new()),
        local_on_open: std::sync::atomic::AtomicBool::new(false),
        local_off: true,
    };
    let mut oa_app = unlocked();
    oa_app.s_addr = "bob.org".into();
    ctx.shared.lock().unwrap().resolved_openalias = Some(crate::ResolvedOpenAlias {
        alias: "alice.org".into(),
        row: None,
        address: REVIEW_TEST_ADDR.into(),
        msg: "resolved alice.org".into(),
    });
    crate::refresh_view(&ctx.shared, &mut oa_app);
    assert_eq!(
        oa_app.s_addr, "bob.org",
        "stale OpenAlias reply must not overwrite edited destination"
    );
}

/// Every funded address has to be reachable: the list takes the rows the
/// pane has, and PgUp/PgDn walk the rest.
#[test]
fn receive_pane_reaches_every_holding() {
    let mut app = unlocked();
    app.set_pane(Pane::Receive);
    app.view.holdings = (1..=40)
        .map(|i| AddressBalance {
            subaddress: Some((0, i)),
            amount: u64::from(41 - i) * 1_000_000_000_000,
        })
        .collect();
    let rows = |out: &str| {
        (1..=40)
            .filter(|i| out.contains(&format!("sub {i} ")))
            .collect::<Vec<_>>()
    };

    assert_eq!(rows(&draw(&app, 100, 70)).len(), 40, "tall pane lists all");

    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..40 {
        let out = draw(&app, 100, 30);
        assert!(out.contains("esc back"), "key hint stays:\n{out}");
        seen.extend(rows(&out));
        app.page(1);
    }
    assert_eq!(seen.len(), 40, "paging reaches every row: {seen:?}");

    // Paging past the end must not bank presses that PgUp has to undo.
    let end = draw(&app, 100, 30);
    app.page(-1);
    assert_ne!(rows(&draw(&app, 100, 30)), rows(&end), "PgUp moves at once");
}

/// An empty subaddress is still the user's: it is listed at zero, below
/// the funded ones, rather than left out.
#[test]
fn receive_pane_lists_empty_subaddresses_at_zero() {
    let mut app = unlocked();
    app.set_pane(Pane::Receive);
    app.view.known = 3;
    app.receive_index = Some(0);
    let out = draw(&app, 100, 50);
    let at = |name: &str| out.find(name).unwrap_or_else(|| panic!("{name}:\n{out}"));
    assert!(at("sub 12 ") < at("sub 1 "), "funded first:\n{out}");
    assert!(
        at("sub 1 ") < at("sub 2 ") && at("sub 2 ") < at("sub 3 "),
        "{out}"
    );
    assert_eq!(
        out.lines().filter(|l| l.contains(" 0 XMR")).count(),
        3,
        "one zero row each:\n{out}"
    );
}
