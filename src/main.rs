mod cmd;
mod daemon;
mod nodes;
#[cfg(feature = "local-node")]
mod local;
mod swap;
mod tui;
mod wallet;

use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::*,
};
use ratatui::prelude::*;
use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::runtime::Runtime;

use monero_address::Network;
use monero_simple_request_rpc::SimpleRequestTransport;
use ratatui_image::protocol::Protocol;
use monero_wallet::address::MoneroAddress;
use tui::{App, Focus, HistoryRow, Overlay};
use wallet::{
    build_and_send, default_file, open, parse_xmr, save, scan_batch, Daemon, Keys, OpenWallet,
};

pub struct Shared {
    pub wallet: Option<Arc<tokio::sync::Mutex<OpenWallet>>>,
    pub daemon: Option<Daemon>,
    pub daemon_url: String,
    pub network: Network,
    pub tip: u64,
    pub notice: String,
    pub gen: u64,
    pub swap_rate: Option<swap::Rate>,
    pub swap_trade: Option<swap::Trade>,
    pub swap_msg: String,
    pub swap_key: String,
    pub swap_markup: String,
    #[cfg(feature = "local-node")]
    pub local: Option<local::LocalNode>,
}

impl Shared {
    fn bump_gen(&mut self) -> u64 {
        self.gen += 1;
        self.gen
    }
}

struct Ctx {
    rt: Runtime,
    shared: Arc<Mutex<Shared>>,
}

fn network_of(idx: usize) -> Network {
    [Network::Mainnet, Network::Stagenet, Network::Testnet][idx.min(2)]
}

fn main() -> io::Result<()> {
    // A panic mid-loop would otherwise leave the terminal in raw mode on
    // the alternate screen: restore it first, then let the default hook
    // print the panic normally.
    let orig_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        orig_hook(info);
    }));
    let rt = Runtime::new().expect("tokio runtime");
    let ctx = Ctx {
        rt,
        shared: Arc::new(Mutex::new(Shared {
            wallet: None,
            daemon: None,
            daemon_url: String::new(),
            network: Network::Mainnet,
            tip: 0,
            notice: String::new(),
            gen: 0,
            swap_rate: None,
            swap_trade: None,
            swap_msg: String::new(),
            swap_key: String::new(),
            swap_markup: String::new(),
            #[cfg(feature = "local-node")]
            local: None,
        })),
    };
    let mut app = App::new();
    // Terminal query must run before raw mode / alternate screen.
    let (logo, gfx) = init_logo();
    app.logo = logo;
    app.toast_now(&gfx);

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    loop {
        refresh_view(&ctx.shared, &mut app);
        terminal.draw(|f| app.draw(f))?;
        if event::poll(Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                // Release events double every keystroke on some
                // terminals (kitty keyboard protocol, Windows).
                if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                    continue;
                }
                if handle_key(&ctx, &mut app, key.code, key.modifiers) {
                    break;
                }
            }
        }
        if app.should_quit {
            break;
        }
    }

    // Save on quit (best effort).
    let w = ctx.shared.lock().unwrap().wallet.clone();
    if let Some(w) = w {
        ctx.rt.block_on(async {
            let w = w.lock().await;
            let _ = save(&w);
        });
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}

/// Copy wallet/daemon/swap snapshot into the render view.
fn refresh_view(shared: &Arc<Mutex<Shared>>, app: &mut App) {
    let mut sh = shared.lock().unwrap();
    app.daemon.url = sh.daemon_url.clone();
    app.daemon.height = sh.tip;
    app.sync_notice(&sh.notice.clone());
    app.view.tip = sh.tip;
    app.swap.rate = sh.swap_rate.clone();
    app.swap.trade = sh.swap_trade.clone();
    app.swap.message = sh.swap_msg.clone();
    // Auto-fill the send form when an xmr-funded swap is created.
    if let Some(t) = &app.swap.trade {
        if t.ticker_from == "xmr" && app.swap_paid_for.as_deref() != Some(&t.trade_id) {
            app.swap_paid_for = Some(t.trade_id.clone());
            app.s_addr = t.deposit_addr.clone();
            app.s_amount = format!("{:.12}", t.amount_from);
            app.send_confirm = None;
            app.toast_now("swap deposit filled — /send to review + broadcast");
        }
    }
    sh.swap_key = app.swap.trocador_key.clone();
    sh.swap_markup = app.swap.markup.clone();
    if let Some(w) = sh.wallet.clone() {
        drop(sh);
        if let Ok(w) = w.try_lock() {
            app.view.loaded = true;
            app.view.address = w.address();
            app.view.balance = w.balance();
            app.view.unlocked = w.unlocked_balance(app.view.tip);
            app.view.scanned = w.scanned;
            app.daemon.scanned = w.scanned;
            app.daemon.synced = app.view.tip > 0 && w.scanned >= app.view.tip;
            app.view.history = w
                .history
                .iter()
                .map(|h| HistoryRow {
                    kind: match h.kind {
                        wallet::EntryKind::In => '+',
                        wallet::EntryKind::Out => '-',
                    },
                    height: h.height,
                    amount: h.amount,
                    tx_hash: hex::encode(h.tx_hash),
                    label: h.label.clone(),
                })
                .collect();
        }
    }
}

fn toast(ctx: &Ctx, msg: &str) {
    ctx.shared.lock().unwrap().notice = msg.to_string();
}

/// Pre-encode the logo as unicode halfblocks — pure cells, no
/// terminal-specific placement. Kitty placement doubled the logo on
/// Ghostty (two stacked copies, one gray) and ratatui-image has no
/// delete API, so stateful graphics aren't worth it for a static mark.
/// None → block-art fallback.
fn init_logo() -> (Option<Protocol>, String) {
    let img = match image::load_from_memory(include_bytes!("../assets/xmr-symbol.png")) {
        Ok(img) => img,
        Err(_) => return (None, "gfx: bad png (ascii)".to_string()),
    };
    // Composite transparent PNG onto the TUI background (0x1A1B1E) before
    // handing to ratatui-image. The halfblocks encoder does `to_rgb8()`
    // which drops alpha — transparent pixels would become black (0,0,0)
    // and appear as black squares around the logo. Also pre-blends
    // semi-transparent antialiased edges so Triangle filtering inside
    // halfblocks (on RGB) produces correctly blended edge colors.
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
    let rgb = image::DynamicImage::ImageRgba8(rgba).to_rgb8();
    let composited = image::DynamicImage::ImageRgb8(rgb);
    match ratatui_image::protocol::halfblocks::Halfblocks::new(
        composited,
        ratatui::layout::Rect::new(0, 0, tui::LOGO_W, tui::LOGO_H),
    ) {
        Ok(hb) => (Some(Protocol::Halfblocks(hb)), "gfx: halfblocks".to_string()),
        Err(_) => (None, "gfx: encode failed (ascii)".to_string()),
    }
}

/// Prompt owns the keyboard unless a field is focused.
/// Returns true when the app should exit.
fn handle_key(ctx: &Ctx, app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.contains(KeyModifiers::CONTROL) {
        return code == KeyCode::Char('c');
    }
    match code {
        KeyCode::Esc => {
            app.overlay = None;
            app.send_confirm = None;
            app.focus = None;
            app.prompt.clear();
            app.menu_sel = 0;
            app.send_msg.clear();
            false
        }
        KeyCode::Tab => {
            app.cycle_focus();
            false
        }
        KeyCode::Backspace => {
            if app.focus.is_some() {
                app.backspace();
            } else {
                app.prompt.pop();
                app.menu_sel = 0;
            }
            false
        }
        KeyCode::Up => {
            if app.overlay == Some(Overlay::Swap) {
                if app.quote_sel > 0 {
                    app.quote_sel -= 1;
                }
            } else if app.overlay == Some(Overlay::Node) {
                if app.node_sel > 0 {
                    app.node_sel -= 1;
                }
            } else {
                app.menu_move(-1);
            }
            false
        }
        KeyCode::Down => {
            if app.overlay == Some(Overlay::Swap) {
                if let Some(r) = &app.swap.rate {
                    if app.quote_sel + 1 < r.quotes.len().min(6) {
                        app.quote_sel += 1;
                    }
                }
            } else if app.overlay == Some(Overlay::Node) {
                let n = nodes::for_network_idx(app.network_idx).len();
                if app.node_sel + 1 < n {
                    app.node_sel += 1;
                }
            } else {
                app.menu_move(1);
            }
            false
        }
        KeyCode::Enter => action_enter(ctx, app),
        KeyCode::Char(c) => {
            if app.focus.is_some() {
                app.type_char(c);
            } else {
                app.prompt.push(c);
                app.menu_sel = 0;
            }
            false
        }
        _ => false,
    }
}

/// Resolve the prompt the same way everywhere: explicit args win,
/// otherwise the highlighted `/` menu match runs.
fn resolve_prompt(app: &App) -> Option<cmd::Parsed> {
    let p = app.prompt.trim();
    if !p.starts_with('/') {
        return None;
    }
    if p.contains(' ') {
        return cmd::parse(p);
    }
    let matches = app.menu_matches();
    matches
        .get(app.menu_sel.min(matches.len().saturating_sub(1)))
        .and_then(|m| cmd::parse(&format!("/{}", m.name)))
}

fn action_enter(ctx: &Ctx, app: &mut App) -> bool {
    // Seed backup must be acknowledged first.
    if app.pending_backup.is_some() {
        app.pending_backup = None;
        return false;
    }
    // No wallet yet — but an open overlay (the node picker) still owns
    // Enter. Otherwise picking a node would fall through to do_unlock.
    if !app.unlocked && app.overlay.is_none() {
        let p = app.prompt.trim().to_string();
        if !p.starts_with('/') {
            if p.is_empty() {
                do_unlock(ctx, app);
            } else {
                app.unlock_msg = "type / for commands".to_string();
            }
            app.menu_sel = 0;
            return false;
        }
        match resolve_prompt(app) {
            Some(cmd::Parsed::UnlockMode(m)) => {
                app.unlock_mode = match m {
                    cmd::UnlockModeCmd::Create => tui::UnlockMode::Create,
                    cmd::UnlockModeCmd::Restore => tui::UnlockMode::Restore,
                    cmd::UnlockModeCmd::Open => tui::UnlockMode::Open,
                };
                app.prompt.clear();
                // Land in the first field: otherwise keystrokes keep going
                // to the `/` prompt and the form looks dead.
                app.focus_first();
            }
            Some(cmd::Parsed::Network { arg }) => network_cmd(ctx, app, arg),
            // Connecting is just HTTP — no wallet needed.
            Some(cmd::Parsed::Connect { arg }) => match arg.as_deref() {
                #[cfg(feature = "local-node")]
                Some("local") => {
                    app.unlock_msg =
                        "open a wallet first — then /connect local".to_string()
                }
                #[cfg(not(feature = "local-node"))]
                Some("local") => {
                    app.unlock_msg =
                        "embedded node needs `--features local-node` build".to_string()
                }
                Some(a) => {
                    let url = nodes::resolve(app.network_idx, a);
                    app.u_daemon = url.clone();
                    app.node_url = url.clone();
                    app.prompt.clear();
                    connect_daemon(ctx, url);
                }
                None => {
                    app.overlay = Some(Overlay::Node);
                    app.focus = None;
                    app.node_sel = 0;
                    app.prompt.clear();
                }
            },
            Some(cmd::Parsed::Quit) => return true,
            Some(_) => app.unlock_msg = "that needs an open wallet".to_string(),
            None => app.unlock_msg = "unknown command".to_string(),
        }
        app.menu_sel = 0;
        return false;
    }
    // Overlays: Enter = primary action.
    if let Some(o) = app.overlay {
        match o {
            // Send/Receive/Swap genuinely need keys; Node is plain HTTP.
            _ if !app.unlocked && o != Overlay::Node => {
                app.unlock_msg = "that needs an open wallet".to_string();
            }
            Overlay::Send => {
                if app.send_confirm.is_none() {
                    send_review(ctx, app);
                } else {
                    send_broadcast(ctx, app);
                }
            }
            Overlay::Receive => {
                copy_osc52(&app.view.address);
                toast(ctx, "address copied (OSC52)");
            }
            Overlay::Swap => {
                match &app.swap.trade {
                    Some(t) if !t.status.done() => swap_refresh(ctx),
                    _ if app.swap.rate.is_some() => swap_create(ctx, app),
                    _ => swap_quote(ctx, app),
                }
            }
            Overlay::Node => {
                // Enter acts on what you're pointing at: custom field wins
                // when focused, otherwise the highlighted pick.
                // Locked: no RPC yet — stash the pick into the unlock form.
                let url = if app.focus == Some(Focus::NodeUrl) && !app.node_url.trim().is_empty()
                {
                    Some(app.node_url.clone())
                } else {
                    let list = nodes::for_network_idx(app.network_idx);
                    let i = app.node_sel.min(list.len().saturating_sub(1));
                    list.get(i).map(|r| r.url())
                };
                if let Some(url) = url {
                    // Locked or not, connecting is just HTTP. The URL is
                    // stashed too so unlock auto-connects to the same node.
                    app.u_daemon = url.clone();
                    app.node_url = url.clone();
                    if !app.unlocked {
                        app.overlay = None;
                        app.focus = None;
                    }
                    connect_daemon(ctx, url);
                }
            }
        }
        return false;
    }
    // No overlay: resolve the prompt.
    let p = app.prompt.trim().to_string();
    if !p.starts_with('/') {
        if !p.is_empty() {
            toast(ctx, "type / for commands");
        }
        return false;
    }
    let resolved = resolve_prompt(app);
    match resolved {
        Some(c) => return run_command(ctx, app, c),
        None => toast(ctx, "unknown command"),
    }
    app.prompt.clear();
    app.menu_sel = 0;
    false
}

/// Run a parsed slash command. Returns true to quit.
fn run_command(ctx: &Ctx, app: &mut App, c: cmd::Parsed) -> bool {
    app.prompt.clear();
    app.menu_sel = 0;
    match c {
        cmd::Parsed::Send { amount, dest } => {
            if let Some(a) = amount {
                app.s_amount = a;
            }
            if let Some(d) = dest {
                app.s_addr = d;
            }
            app.overlay = Some(Overlay::Send);
            app.send_confirm = None;
            app.send_msg.clear();
            if !app.s_amount.is_empty() && !app.s_addr.is_empty() {
                app.focus = None;
                send_review(ctx, app);
            } else {
                app.focus = Some(Focus::SAddr);
            }
        }
        cmd::Parsed::Receive => {
            app.overlay = Some(Overlay::Receive);
            app.focus = None;
        }
        cmd::Parsed::Swap => {
            app.overlay = Some(Overlay::Swap);
            app.focus = Some(Focus::SwAmount);
        }
        cmd::Parsed::Connect { arg } => match arg.as_deref() {
            #[cfg(feature = "local-node")]
            Some("local") => {
                if app.unlocked {
                    launch_local(ctx, app.network_name().to_string())
                } else {
                    app.unlock_msg = "open a wallet first — then /connect local".to_string();
                }
            }
            #[cfg(not(feature = "local-node"))]
            Some("local") => {
                if app.unlocked {
                    toast(ctx, "embedded node needs `--features local-node` (AGPL) build");
                } else {
                    app.unlock_msg =
                        "embedded node needs `--features local-node` (AGPL) build".to_string();
                }
            }
            Some(a) => {
                let url = nodes::resolve(app.network_idx, a);
                if app.unlocked {
                    app.node_url = url.clone();
                    connect_daemon(ctx, url);
                } else {
                    app.u_daemon = url.clone();
                    app.unlock_msg = format!("will use {url} on unlock");
                }
            }
            None => {
                app.overlay = Some(Overlay::Node);
                app.focus = None;
                app.node_sel = 0;
            }
        },
        cmd::Parsed::Network { arg } => network_cmd(ctx, app, arg),
        cmd::Parsed::Set { key, value } => match key.as_str() {
            "key" => {
                app.swap.trocador_key = value;
                toast(ctx, "trocador key set");
            }
            "markup" => {
                app.swap.markup = value;
                toast(ctx, "markup set (0/1/1.65/3, empty = share)");
            }
            _ => toast(ctx, "usage: /set key|markup <value>"),
        },
        cmd::Parsed::Copy => {
            copy_osc52(&app.view.address);
            toast(ctx, "address copied (OSC52)");
        }
        cmd::Parsed::Save => save_now(ctx),
        cmd::Parsed::UnlockMode(_) => toast(ctx, "wallet already open"),
        cmd::Parsed::Quit => return true,
    }
    false
}

fn network_cmd(ctx: &Ctx, app: &mut App, arg: Option<String>) {
    if app.unlocked {
        toast(ctx, &format!("on {} — reopen wallet to switch", app.network_name()));
        app.prompt.clear();
        return;
    }
    match arg.as_deref().map(|s| s.to_lowercase()).as_deref() {
        Some("mainnet") | Some("main") => app.network_idx = 0,
        Some("stagenet") | Some("stage") => app.network_idx = 1,
        Some("testnet") | Some("test") => app.network_idx = 2,
        Some(_) => {
            app.unlock_msg = "usage: /network mainnet|stagenet|testnet".to_string();
        }
        None => {
            app.unlock_msg = format!("network: {} — /network stagenet", app.network_name());
        }
    }
    app.prompt.clear();
}

// --- unlock -----------------------------------------------------------

fn do_unlock(ctx: &Ctx, app: &mut App) {
    let network = network_of(app.network_idx);
    let name = app.u_name.trim().to_string();
    let pass = app.u_password.clone();
    if name.is_empty() || pass.is_empty() {
        app.unlock_msg = "name and password required".to_string();
        return;
    }
    let file = default_file(&name);
    let res: Result<OpenWallet, String> = match app.unlock_mode {
        tui::UnlockMode::Create => {
            if file.exists() {
                Err("wallet file exists — use open mode".to_string())
            } else {
                let (keys, words) = Keys::generate_mnemonic();
                let mut w = OpenWallet::new(keys, network, 0);
                w.file = file;
                w.password = zeroize::Zeroizing::new(pass);
                match save(&w) {
                    Ok(()) => {
                        app.pending_backup = Some(words.to_string());
                        Ok(w)
                    }
                    Err(e) => Err(e),
                }
            }
        }
        tui::UnlockMode::Restore => {
            // Auto-detect: spaces = mnemonic, colon = legacy hex pair.
            let keys = if app.u_seed.contains(':') {
                match Keys::from_pair_hex(&app.u_seed) {
                    Ok(k) => k,
                    Err(e) => return app.unlock_msg = e,
                }
            } else {
                match Keys::from_seed_words(&app.u_seed) {
                    Ok(k) => k,
                    Err(e) => return app.unlock_msg = e,
                }
            };
            let restore = if app.u_height.trim().is_empty() {
                0
            } else {
                match app.u_height.trim().parse() {
                    Ok(h) => h,
                    Err(_) => {
                        app.unlock_msg = "bad restore height".to_string();
                        return;
                    }
                }
            };
            let mut w = OpenWallet::new(keys, network, restore);
            w.scanned = restore;
            w.file = file;
            w.password = zeroize::Zeroizing::new(pass);
            match save(&w) {
                Ok(()) => Ok(w),
                Err(e) => Err(e),
            }
        }
        tui::UnlockMode::Open => open(&file, &pass, Some(network)),
    };
    match res {
        Ok(w) => {
            let addr = w.address();
            {
                let mut sh = ctx.shared.lock().unwrap();
                sh.network = network;
                sh.wallet = Some(Arc::new(tokio::sync::Mutex::new(w)));
                sh.notice = "wallet open".to_string();
            }
            app.unlocked = true;
            app.view.address = addr;
            app.node_url = app.u_daemon.clone();
            app.focus = None;
            app.prompt.clear();
            app.unlock_msg.clear();
            app.u_password.clear();
            app.u_seed.clear();
            if !app.u_daemon.trim().is_empty() {
                connect_daemon(ctx, app.u_daemon.clone());
            }
        }
        Err(e) => app.unlock_msg = e,
    }
}

// --- daemon + scan -----------------------------------------------------

fn connect_daemon(ctx: &Ctx, url: String) {
    let shared = ctx.shared.clone();
    {
        let mut sh = shared.lock().unwrap();
        sh.daemon_url = url.clone();
        sh.notice = format!("connecting {url}…");
    }
    ctx.rt.spawn(async move {
        match SimpleRequestTransport::new(url.clone()).await {
            Ok(daemon) => {
                use monero_wallet::interface::ProvidesBlockchainMeta;
                match daemon.latest_block_number().await {
                    Ok(tip) => {
                        let gen = {
                            let mut sh = shared.lock().unwrap();
                            sh.daemon = Some(daemon.clone());
                            sh.tip = tip as u64;
                            sh.notice = format!("connected, tip {tip}");
                            sh.bump_gen()
                        };
                        tokio::spawn(scan_loop(shared.clone(), daemon, gen));
                    }
                    Err(e) => {
                        shared.lock().unwrap().notice = format!("tip: {e}");
                    }
                }
            }
            Err(e) => {
                shared.lock().unwrap().notice = format!("connect: {e}");
            }
        }
    });
}

async fn scan_loop(shared: Arc<Mutex<Shared>>, daemon: Daemon, gen: u64) {
    use monero_wallet::interface::ProvidesBlockchainMeta;
    let mut since_save = 0u64;
    loop {
        let wallet = {
            let sh = shared.lock().unwrap();
            if sh.gen != gen {
                return; // superseded
            }
            sh.wallet.clone()
        };
        let Some(wallet) = wallet else { return };
        let from_h = wallet.lock().await.scanned;
        let tip = shared.lock().unwrap().tip;
        if tip > 0 && from_h > tip {
            tokio::time::sleep(Duration::from_secs(30)).await;
            if let Ok(t) = daemon.latest_block_number().await {
                shared.lock().unwrap().tip = t as u64;
            }
            continue;
        }
        let mut w = wallet.lock().await;
        match scan_batch(&daemon, &mut w, from_h, 200).await {
            Ok(batch) => {
                since_save += batch.to_height.saturating_sub(from_h);
                let scanned = w.scanned;
                drop(w);
                {
                    let mut sh = shared.lock().unwrap();
                    let mut notice = format!("scanned {scanned}");
                    if batch.new_outputs > 0 {
                        notice += &format!(" (+{} outputs)", batch.new_outputs);
                    }
                    sh.notice = notice;
                }
                if since_save >= 2000 {
                    since_save = 0;
                    let w = wallet.lock().await;
                    let _ = save(&w);
                }
            }
            Err(e) => {
                drop(w);
                shared.lock().unwrap().notice = format!("scan: {e}");
                tokio::time::sleep(Duration::from_secs(15)).await;
            }
        }
    }
}

// --- send ---------------------------------------------------------------

fn send_review(ctx: &Ctx, app: &mut App) {
    let (wallet, network, tip) = {
        let sh = ctx.shared.lock().unwrap();
        (sh.wallet.clone(), sh.network, sh.tip)
    };
    let Some(wallet) = wallet else {
        app.send_msg = "no wallet".to_string();
        return;
    };
    let Ok(w) = wallet.try_lock() else {
        app.send_msg = "wallet busy, try again".to_string();
        return;
    };
    let dest = match MoneroAddress::from_str(network, app.s_addr.trim()) {
        Ok(a) => a,
        Err(_) => {
            app.send_msg = "bad address (wrong network?)".to_string();
            return;
        }
    };
    let amount = match parse_xmr(&app.s_amount) {
        Ok(a) if a > 0 => a,
        _ => {
            app.send_msg = "bad amount".to_string();
            return;
        }
    };
    if dest.to_string() == w.address() {
        app.send_msg = "refusing self-send (change handles that)".to_string();
        return;
    }
    let mut cands: Vec<u64> = w
        .outputs
        .iter()
        .filter(|o| !o.spent && o.seen_height + wallet::UNLOCK_WINDOW <= tip)
        .map(|o| o.amount)
        .collect();
    cands.sort();
    if cands.is_empty() {
        app.send_msg = "no unlocked outputs (10-block lock)".to_string();
        return;
    }
    let take = 2.min(cands.len());
    let inputs_sum: u64 = cands[..take].iter().sum();
    if inputs_sum <= amount {
        app.send_msg = "amount exceeds unlocked balance".to_string();
        return;
    }
    app.send_confirm = Some(tui::SendConfirm {
        dest: app.s_addr.trim().to_string(),
        amount,
        inputs_sum,
        n_inputs: take,
    });
    app.send_msg.clear();
    app.focus = None;
}

fn send_broadcast(ctx: &Ctx, app: &mut App) {
    let c = match app.send_confirm.take() {
        Some(c) => c,
        None => return,
    };
    let shared = ctx.shared.clone();
    let network = shared.lock().unwrap().network;
    let Ok(dest) = MoneroAddress::from_str(network, &c.dest) else {
        return;
    };
    app.send_msg = "building + broadcasting…".to_string();
    ctx.rt.spawn(async move {
        let (wallet, daemon, tip) = {
            let sh = shared.lock().unwrap();
            (sh.wallet.clone(), sh.daemon.clone(), sh.tip)
        };
        let (Some(wallet), Some(daemon)) = (wallet, daemon) else {
            shared.lock().unwrap().notice = "no wallet/daemon".to_string();
            return;
        };
        let mut w = wallet.lock().await;
        match build_and_send(&daemon, &mut w, &dest, c.amount, tip).await {
            Ok(res) => {
                let _ = save(&w);
                shared.lock().unwrap().notice = format!(
                    "sent {} ({} inputs of {}, tx {})",
                    wallet::format_xmr(c.amount),
                    res.n_inputs,
                    wallet::format_xmr(res.inputs_sum),
                    hex::encode(res.tx_hash)
                );
            }
            Err(e) => {
                shared.lock().unwrap().notice = format!("send failed: {e}");
            }
        }
    });
}

fn save_now(ctx: &Ctx) {
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let w = shared.lock().unwrap().wallet.clone();
        if let Some(w) = w {
            let w = w.lock().await;
            let msg = match save(&w) {
                Ok(()) => "wallet saved".to_string(),
                Err(e) => format!("save: {e}"),
            };
            shared.lock().unwrap().notice = msg;
        }
    });
}

// --- swap ---------------------------------------------------------------

fn trocador_client(app: &App) -> swap::Trocador {
    swap::Trocador::new(app.swap.trocador_key.clone(), app.swap.markup.clone())
}

fn ticker_net(t: &str) -> &str {
    match t.to_lowercase().as_str() {
        "eth" => "ERC20",
        "usdt" | "usdc" => "ERC20",
        "trx" => "TRC20",
        _ => "Mainnet",
    }
}

fn swap_quote(ctx: &Ctx, app: &mut App) {
    let t = trocador_client(app);
    let from = app.swap.from.to_lowercase();
    let to = app.swap.to.to_lowercase();
    let amount: f64 = app.swap.amount.trim().parse().unwrap_or(0.0);
    if amount <= 0.0 {
        app.swap.message = "enter an amount first".to_string();
        return;
    }
    if from == to {
        app.swap.message = "pick two different tickers".to_string();
        return;
    }
    let shared = ctx.shared.clone();
    {
        let mut sh = shared.lock().unwrap();
        sh.swap_msg = "quoting…".to_string();
    }
    ctx.rt.spawn(async move {
        let msg = match t
            .quote(&from, &to, ticker_net(&from), ticker_net(&to), amount)
            .await
        {
            Ok(rate) => {
                let mut sh = shared.lock().unwrap();
                sh.swap_rate = Some(rate);
                sh.swap_trade = None;
                sh.swap_msg.clear();
                return;
            }
            Err(e) => e,
        };
        shared.lock().unwrap().swap_msg = msg;
    });
}

fn swap_create(ctx: &Ctx, app: &mut App) {
    let rate = match app.swap.rate.clone() {
        Some(r) => r,
        None => {
            app.swap.message = "quote first (enter)".to_string();
            return;
        }
    };
    let quotes = rate.quotes.clone();
    let sel = app.quote_sel.min(quotes.len().saturating_sub(1));
    let provider = quotes
        .get(sel)
        .map(|q| q.provider.clone())
        .unwrap_or_else(|| rate.provider.clone());
    let t = trocador_client(app);
    let (from, to) = (app.swap.from.to_lowercase(), app.swap.to.to_lowercase());
    let payout = if app.swap.payout_addr.trim().is_empty() {
        app.view.address.clone()
    } else {
        app.swap.payout_addr.clone()
    };
    if payout.is_empty() {
        app.swap.message = "payout address needed".to_string();
        return;
    }
    let refund = app.view.address.clone();
    let shared = ctx.shared.clone();
    shared.lock().unwrap().swap_msg = "creating swap…".to_string();
    ctx.rt.spawn(async move {
        let msg = match t
            .create(
                &rate.trade_id,
                &from,
                &to,
                ticker_net(&from),
                ticker_net(&to),
                rate.amount_from,
                &payout,
                &refund,
                &provider,
                false,
            )
            .await
        {
            Ok(trade) => {
                let mut sh = shared.lock().unwrap();
                sh.swap_trade = Some(trade);
                sh.swap_msg.clear();
                return;
            }
            Err(e) => e,
        };
        shared.lock().unwrap().swap_msg = msg;
    });
}

fn swap_refresh(ctx: &Ctx) {
    let shared = ctx.shared.clone();
    let (t, id) = {
        let sh = shared.lock().unwrap();
        let id = sh.swap_trade.clone().map(|t| t.trade_id).unwrap_or_default();
        if id.is_empty() {
            return;
        }
        (
            swap::Trocador::new(sh.swap_key.clone(), sh.swap_markup.clone()),
            id,
        )
    };
    ctx.rt.spawn(async move {
        match t.status(&id).await {
            Ok(trade) => {
                let mut sh = shared.lock().unwrap();
                sh.swap_trade = Some(trade);
                sh.swap_msg.clear();
            }
            Err(e) => {
                shared.lock().unwrap().swap_msg = e;
            }
        }
    });
}

// --- local node (phase 3) -------------------------------------------------

#[cfg(feature = "local-node")]
fn launch_local(ctx: &Ctx, network: String) {
    // Cuprate's launch future is not Send (preview wart), so it runs on a
    // dedicated OS thread driving block_on instead of a tokio task.
    let handle = ctx.rt.handle().clone();
    let shared = ctx.shared.clone();
    {
        let mut sh = shared.lock().unwrap();
        sh.daemon_url = local::default_rpc_url(&network);
        sh.notice = format!("launching embedded cuprate ({network}, ~200GB mainnet)…");
    }
    std::thread::spawn(move || {
        handle.block_on(async {
            match local::launch(&network).await {
                Ok(node) => {
                    let url = node.rpc_url.clone();
                    {
                        let mut sh = shared.lock().unwrap();
                        sh.local = Some(node);
                        sh.daemon_url = url.clone();
                    }
                    connect_daemon_inner(shared.clone(), url).await;
                }
                Err(e) => {
                    shared.lock().unwrap().notice = format!("local launch: {e}");
                }
            }
        });
    });
}

#[cfg(feature = "local-node")]
async fn connect_daemon_inner(shared: Arc<Mutex<Shared>>, url: String) {
    match SimpleRequestTransport::new(url).await {
        Ok(daemon) => {
            use monero_wallet::interface::ProvidesBlockchainMeta;
            match daemon.latest_block_number().await {
                Ok(tip) => {
                    let gen = {
                        let mut sh = shared.lock().unwrap();
                        sh.daemon = Some(daemon.clone());
                        sh.tip = tip as u64;
                        sh.notice = format!("local node up, tip {tip}");
                        sh.bump_gen()
                    };
                    tokio::spawn(scan_loop(shared.clone(), daemon, gen));
                }
                Err(e) => {
                    shared.lock().unwrap().notice = format!("local tip: {e}");
                }
            }
        }
        Err(e) => {
            shared.lock().unwrap().notice = format!("local rpc: {e}");
        }
    }
}

#[cfg(not(feature = "local-node"))]
#[allow(dead_code)]
fn launch_local(_ctx: &Ctx, _network: String) {}

// --- receive copy ---------------------------------------------------------

fn copy_osc52(text: &str) {
    use base64::Engine as _;
    let enc = base64::engine::general_purpose::STANDARD.encode(text);
    let seq = format!("\x1b]52;c;{enc}\x07");
    let _ = io::stdout().write_all(seq.as_bytes());
    let _ = io::stdout().flush();
}
