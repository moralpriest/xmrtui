mod cmd;
mod daemon;
mod theme;
mod tui;
#[cfg(test)]
mod render_tests;

// The wallet, daemon transport, curated node list and swap client are
// UI-free and live in `xmrtui-core`, so the MCP server shares them
// rather than a second copy.
use xmrtui_core::{nodes, swap, wallet};
#[cfg(feature = "local-node")]
use xmrtui_core::local;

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
use theme::Severity;
use tui::{App, HistoryRow, Pane};
use wallet::{
    build_and_send, default_file, open, parse_xmr, save, scan_batch, Daemon, Keys, OpenWallet,
};

pub struct Shared {
    pub wallet: Option<Arc<tokio::sync::Mutex<OpenWallet>>>,
    pub daemon: Option<Daemon>,
    pub daemon_url: String,
    pub daemon_status: daemon::ConnStatus,
    pub daemon_error: String,
    pub network: Network,
    pub tip: u64,
    pub notice: String,
    /// Severity for the next notice, so the footer can colour errors
    /// instead of showing them as progress.
    pub notice_sev: Severity,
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

    /// The single channel the worker threads talk to the UI through.
    fn say(&mut self, sev: Severity, msg: impl Into<String>) {
        self.notice_sev = sev;
        self.notice = msg.into();
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            wallet: None,
            daemon: None,
            daemon_url: String::new(),
            daemon_status: daemon::ConnStatus::Idle,
            daemon_error: String::new(),
            network: Network::Mainnet,
            tip: 0,
            notice: String::new(),
            notice_sev: Severity::Info,
            gen: 0,
            swap_rate: None,
            swap_trade: None,
            swap_msg: String::new(),
            swap_key: String::new(),
            swap_markup: String::new(),
            #[cfg(feature = "local-node")]
            local: None,
        }
    }
}

struct Ctx {
    rt: Runtime,
    shared: Arc<Mutex<Shared>>,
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
        shared: Arc::new(Mutex::new(Shared::default())),
    };
    let mut app = App::new();
    // Terminal query must run before raw mode / alternate screen.
    let (logo, logo_sm, gfx) = init_logo();
    app.logo = logo;
    app.logo_sm = logo_sm;
    app.flash(Severity::Info, &gfx);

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
    app.daemon.status = sh.daemon_status.clone();
    app.daemon.error = sh.daemon_error.clone();
    // The embedded node is the only "local" mode, and `Shared` is what
    // actually knows whether one is running. Without the feature there
    // can never be one, so the flag simply stays false.
    #[cfg(feature = "local-node")]
    {
        app.daemon.local = sh.local.is_some();
    }
    app.shared_notice(sh.notice_sev, &sh.notice);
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
            app.flash(Severity::Ok, "swap deposit filled — 2 Send to review + broadcast");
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
            // The table's selection must stay inside the list.
            app.hist_sel = app.hist_sel.min(app.view.history.len().saturating_sub(1));
            if app.view.history.is_empty() {
                app.show_tx = false;
            }
        }
    }
}

fn toast(ctx: &Ctx, msg: impl Into<String>) {
    ctx.shared.lock().unwrap().say(Severity::Info, msg);
}

fn toast_err(ctx: &Ctx, msg: impl Into<String>) {
    ctx.shared.lock().unwrap().say(Severity::Err, msg);
}

/// Pre-encode the logo as unicode halfblocks — pure cells, no
/// terminal-specific placement. Kitty placement doubled the logo on
/// Ghostty (two stacked copies, one gray) and ratatui-image has no
/// delete API, so stateful graphics aren't worth it for a static mark.
/// None → block-art fallback.
fn init_logo() -> (Option<Protocol>, Option<Protocol>, String) {
    let img = match image::load_from_memory(include_bytes!("../assets/xmr-symbol.png")) {
        Ok(img) => img,
        Err(_) => return (None, None, "gfx: bad png (ascii)".to_string()),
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
    let encode = |w, h| {
        ratatui_image::protocol::halfblocks::Halfblocks::new(
            composited.clone(),
            ratatui::layout::Rect::new(0, 0, w, h),
        )
        .ok()
        .map(Protocol::Halfblocks)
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
fn idle(app: &App) -> bool {
    app.focus.is_none() && app.prompt.is_empty() && !app.menu_open()
}

/// Prompt owns the keyboard unless a field is focused.
/// Returns true when the app should exit.
fn handle_key(ctx: &Ctx, app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.contains(KeyModifiers::CONTROL) {
        return code == KeyCode::Char('c');
    }
    // The seed gate takes the whole keyboard: Enter acknowledges, and
    // nothing may navigate away from an unbacked-up seed.
    if app.pending_backup.is_some() {
        if code == KeyCode::Enter {
            app.pending_backup = None;
        }
        return false;
    }
    match code {
        KeyCode::Esc => {
            app.close();
            false
        }
        // `?` is not a second door. It opens the same palette `/` does.
        KeyCode::Char('?') if idle(app) => {
            app.prompt = "/".to_string();
            app.menu_sel = 0;
            false
        }
        // On the debug console `c` starts `clear`, so the copy shortcut
        // stays off that screen.
        KeyCode::Char('c') if idle(app) && app.pane != Pane::Debug => {
            copy_key(ctx, app);
            false
        }
        KeyCode::Tab => {
            app.cycle_focus();
            false
        }
        KeyCode::BackTab => {
            app.cycle_focus_back();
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
            app.nav(-1);
            false
        }
        KeyCode::Down => {
            app.nav(1);
            false
        }
        KeyCode::PageUp => {
            app.page(-1);
            false
        }
        KeyCode::PageDown => {
            app.page(1);
            false
        }
        KeyCode::Home => {
            app.nav(-PAGE_JUMP);
            false
        }
        KeyCode::End => {
            app.nav(PAGE_JUMP);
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

/// Big enough to slam a selection to either end of any list.
const PAGE_JUMP: i32 = 1_000_000;

/// `c` copies whatever the current surface is actually showing: the tx
/// hash in the activity detail, a swap deposit address, else the wallet
/// address. Guessing wrong here is worse than doing nothing, so an empty
/// surface says so instead of copying something else.
fn copy_key(ctx: &Ctx, app: &App) {
    if !app.unlocked {
        toast_err(ctx, "no address yet — unlock first");
        return;
    }
    let text = if app.pane == Pane::Balance && app.show_tx {
        app.selected_tx().map(|h| h.tx_hash.clone())
    } else if app.pane == Pane::Swap {
        app.swap.trade.as_ref().map(|t| t.deposit_addr.clone())
    } else {
        Some(app.view.address.clone())
    };
    match text {
        Some(t) if !t.is_empty() => {
            copy_osc52(&t);
            toast(ctx, "copied (OSC52)");
        }
        _ => toast_err(ctx, "nothing to copy here"),
    }
}

/// Resolve the prompt the same way everywhere: explicit args win,
/// otherwise the highlighted `/` menu match runs.
fn resolve_prompt(app: &App) -> Option<cmd::Parsed> {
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

fn action_enter(ctx: &Ctx, app: &mut App) -> bool {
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
    // Enter on the welcome screen does nothing. The form only exists
    // after /create, /open or /restore, and that is what Enter submits.
    if !app.unlocked {
        if app.lock_pane == Some(Pane::Node) {
            return node_enter(ctx, app);
        }
        if app.form_open && app.prompt.trim().is_empty() {
            do_unlock(ctx, app);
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
        Pane::Swap => match &app.swap.trade {
            Some(t) if !t.status.done() => swap_refresh(ctx),
            _ if app.swap.rate.is_some() => swap_create(ctx, app),
            _ => swap_quote(ctx, app),
        },
        Pane::Node => {
            node_enter(ctx, app);
        }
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

fn open_debug(app: &mut App, clear: bool) {
    if clear {
        app.clear_log();
    }
    app.set_pane(Pane::Debug);
}

fn debug_line(app: &mut App) {
    match app.prompt.trim() {
        "" | "status" => {}
        "clear" => {
            app.clear_log();
            app.flash(Severity::Info, "");
        }
        _ => app.note(Severity::Err, "unknown — status, clear, or /command"),
    }
    app.prompt.clear();
}

/// Which URL Enter connects to. The highlighted pick wins unless the
/// custom field is focused with text in it — otherwise a non-empty
/// default would shadow every list selection (and every pick would dial
/// localhost while looking like seth).
fn pick_node_url(app: &App) -> Option<String> {
    if app.focus == Some(tui::Focus::NodeUrl) && !app.node_url.trim().is_empty() {
        return Some(app.node_url.trim().to_string());
    }
    let list = nodes::for_network_idx(app.network_idx);
    let i = app.node_sel.min(list.len().saturating_sub(1));
    list.get(i).map(|r| r.url())
}

fn node_enter(ctx: &Ctx, app: &mut App) -> bool {
    let url = pick_node_url(app);
    let Some(url) = url else {
        app.note(Severity::Err, "no node selected");
        return false;
    };
    app.u_daemon = url.clone();
    app.node_url = url.clone();
    if !app.unlocked {
        app.lock_pane = None;
        app.focus = None;
    }
    connect_daemon(ctx, url);
    false
}

/// Commands available before a wallet exists. Connecting is just HTTP,
/// so `/node` and `/connect` work locked; everything else is refused with
/// a reason rather than a bare "no".
fn run_command_locked(ctx: &Ctx, app: &mut App, c: cmd::Parsed) -> bool {
    app.prompt.clear();
    app.menu_sel = 0;
    match c {
        cmd::Parsed::UnlockMode(m, name_arg) => {
            app.unlock_mode = match m {
                cmd::UnlockModeCmd::Create => tui::UnlockMode::Create,
                cmd::UnlockModeCmd::Restore => tui::UnlockMode::Restore,
                cmd::UnlockModeCmd::Open => tui::UnlockMode::Open,
            };
            app.form_open = true;
            app.lock_pane = None;
            app.pane = Pane::Balance;
            app.clear_note();
            app.focus = Some(match app.unlock_mode {
                tui::UnlockMode::Restore => tui::Focus::USeed,
                tui::UnlockMode::Open => {
                    app.refresh_wallets();
                    // An explicit `/open name` wins over the highlight. A
                    // name with no file stays typed so Enter can report
                    // it missing instead of opening something else.
                    if let Some(name) = name_arg {
                        app.u_name = name;
                    }
                    if let Some(i) =
                        app.wallet_files.iter().position(|n| *n == app.u_name)
                    {
                        app.wallet_sel = i;
                    }
                    if app.wallet_files.is_empty() {
                        tui::Focus::UName
                    } else {
                        tui::Focus::UPassword
                    }
                }
                _ => tui::Focus::UName,
            });
        }
        cmd::Parsed::Debug { clear } => open_debug(app, clear),
        cmd::Parsed::Network { arg } => network_cmd(ctx, app, arg),
        cmd::Parsed::Connect { arg } => match arg.as_deref() {
            #[cfg(feature = "local-node")]
            Some("local") => {
                app.note(Severity::Err, "open a wallet first — then 5 Node → local")
            }
            #[cfg(not(feature = "local-node"))]
            Some("local") => {
                app.note(Severity::Err, "embedded node needs `--features local-node` build")
            }
            Some(a) => {
                let url = nodes::resolve(app.network_idx, a);
                app.u_daemon = url.clone();
                app.node_url = url.clone();
                connect_daemon(ctx, url);
            }
            None => {
                app.lock_pane = Some(Pane::Node);
                app.focus = None;
                app.node_sel = 0;
            }
        },
        cmd::Parsed::Quit => return true,
        _ => app.note(Severity::Err, "that needs an open wallet"),
    }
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
            app.set_pane(Pane::Send);
            if !app.s_amount.is_empty() && !app.s_addr.is_empty() {
                send_review(ctx, app);
            } else {
                app.focus = Some(tui::Focus::SAddr);
            }
        }
        cmd::Parsed::Receive => app.set_pane(Pane::Receive),
        cmd::Parsed::Swap => {
            app.set_pane(Pane::Swap);
            app.focus = Some(tui::Focus::SwAmount);
        }
        cmd::Parsed::Connect { arg } => match arg.as_deref() {
            #[cfg(feature = "local-node")]
            Some("local") => launch_local(ctx, app.network_name().to_string()),
            #[cfg(not(feature = "local-node"))]
            Some("local") => {
                toast_err(ctx, "embedded node needs `--features local-node` (AGPL) build")
            }
            Some(a) => {
                let url = nodes::resolve(app.network_idx, a);
                app.node_url = url.clone();
                connect_daemon(ctx, url);
            }
            None => {
                app.set_pane(Pane::Node);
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
            _ => toast_err(ctx, "usage: /set key|markup <value>"),
        },
        cmd::Parsed::Copy => copy_key(ctx, app),
        cmd::Parsed::Save => save_now(ctx),
        cmd::Parsed::UnlockMode(_, _) => toast_err(ctx, "wallet already open"),
        cmd::Parsed::Debug { clear } => open_debug(app, clear),
        cmd::Parsed::Quit => return true,
    }
    false
}

fn network_cmd(ctx: &Ctx, app: &mut App, arg: Option<String>) {
    if app.unlocked {
        toast(
            ctx,
            format!("on {} — reopen wallet to switch", app.network_name()),
        );
        app.prompt.clear();
        return;
    }
    match arg.as_deref().map(|s| s.to_lowercase()).as_deref() {
        Some("mainnet") | Some("main") => app.network_idx = 0,
        Some("stagenet") | Some("stage") => app.network_idx = 1,
        Some("testnet") | Some("test") => app.network_idx = 2,
        Some(_) => {
            app.note(Severity::Err, "usage: /network mainnet|stagenet|testnet");
        }
        None => {
            app.note(
                Severity::Info,
                format!("network: {}", app.network_name()),
            );
        }
    }
    app.prompt.clear();
}

// --- unlock -----------------------------------------------------------

fn do_unlock(ctx: &Ctx, app: &mut App) {
    let network = nodes::network_of(app.network_idx);
    let name = app.u_name.trim().to_string();
    let pass = app.u_password.clone();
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
                    Err(e) => return app.note(Severity::Err, e),
                }
            } else {
                match Keys::from_seed_words(&app.u_seed) {
                    Ok(k) => k,
                    Err(e) => return app.note(Severity::Err, e),
                }
            };
            let restore = if app.u_height.trim().is_empty() {
                0
            } else {
                match app.u_height.trim().parse() {
                    Ok(h) => h,
                    Err(_) => {
                        app.note(Severity::Err, "bad restore height");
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
                sh.say(Severity::Ok, "wallet open");
            }
            app.unlocked = true;
            app.view.address = addr;
            app.node_url = app.u_daemon.clone();
            app.focus = None;
            app.prompt.clear();
            app.clear_note();
            app.u_password.clear();
            app.u_seed.clear();
            if !app.u_daemon.trim().is_empty() {
                connect_daemon(ctx, app.u_daemon.clone());
            }
        }
        Err(e) => app.note(Severity::Err, e),
    }
}

// --- daemon + scan -----------------------------------------------------

/// One line for the title bar. Full detail stays in the footer and
/// `/debug`; up there only the shape of the failure fits.
fn short_error(e: &str) -> String {
    let e = e.split("message:").next().unwrap_or(e);
    let e = e.trim().trim_end_matches(['.', ',']);
    if e.contains("refused") {
        return "connection refused".to_string();
    }
    if e.contains("timed out") || e.contains("timeout") {
        return "timed out".to_string();
    }
    if e.contains("dns") || e.contains("resolve") || e.contains("Name or service") {
        return "dns failed".to_string();
    }
    theme::clip(e, 48)
}

fn connect_daemon(ctx: &Ctx, url: String) {
    let shared = ctx.shared.clone();
    {
        let mut sh = shared.lock().unwrap();
        sh.daemon_url = url.clone();
        sh.daemon_status = daemon::ConnStatus::Connecting;
        sh.daemon_error.clear();
        sh.say(Severity::Info, format!("connecting {url}…"));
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
                            sh.daemon_status = daemon::ConnStatus::Ready;
                            sh.daemon_error.clear();
                            sh.say(Severity::Ok, format!("connected, tip {tip}"));
                            sh.bump_gen()
                        };
                        tokio::spawn(scan_loop(shared.clone(), daemon, gen));
                    }
                    Err(e) => {
                        let mut sh = shared.lock().unwrap();
                        sh.daemon_status = daemon::ConnStatus::Failed;
                        sh.daemon_error = short_error(&e.to_string());
                        sh.say(Severity::Err, format!("tip {url}: {e}"));
                    }
                }
            }
            Err(e) => {
                let mut sh = shared.lock().unwrap();
                sh.daemon_status = daemon::ConnStatus::Failed;
                sh.daemon_error = short_error(&e.to_string());
                sh.say(Severity::Err, format!("connect {url}: {e}"));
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
        // Small batches: the wallet lock is held for the whole batch,
        // and refresh_view can only copy the balance while it is free.
        // 200-block batches freeze the UI for minutes on slow links.
        let mut w = wallet.lock().await;
        match scan_batch(&daemon, &mut w, from_h, 50).await {
            Ok(batch) => {
                since_save += batch.to_height.saturating_sub(from_h);
                let scanned = w.scanned;
                drop(w);
                {
                    let mut sh = shared.lock().unwrap();
                    let mut notice = format!("scanned {}", theme::num(scanned));
                    if batch.new_outputs > 0 {
                        notice += &format!(" (+{} outputs)", batch.new_outputs);
                    }
                    sh.say(Severity::Info, notice);
                }
                if since_save >= 2000 {
                    since_save = 0;
                    let w = wallet.lock().await;
                    let _ = save(&w);
                }
            }
            Err(e) => {
                drop(w);
                shared.lock().unwrap().say(Severity::Err, format!("scan: {e}"));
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
        app.note(Severity::Err, "no wallet");
        return;
    };
    let Ok(w) = wallet.try_lock() else {
        app.note(Severity::Err, "wallet busy, try again");
        return;
    };
    let dest = match MoneroAddress::from_str(network, app.s_addr.trim()) {
        Ok(a) => a,
        Err(_) => {
            app.note(Severity::Err, "bad address (wrong network?)");
            return;
        }
    };
    let amount = match parse_xmr(&app.s_amount) {
        Ok(a) if a > 0 => a,
        _ => {
            app.note(Severity::Err, "bad amount");
            return;
        }
    };
    if dest.to_string() == w.address() {
        app.note(Severity::Err, "refusing self-send (change handles that)");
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
        app.note(Severity::Err, "no unlocked outputs (10-block lock)");
        return;
    }
    let take = 2.min(cands.len());
    let inputs_sum: u64 = cands[..take].iter().sum();
    if inputs_sum <= amount {
        app.note(Severity::Err, "amount exceeds unlocked balance");
        return;
    }
    app.send_confirm = Some(tui::SendConfirm {
        dest: app.s_addr.trim().to_string(),
        amount,
        inputs_sum,
        n_inputs: take,
    });
    app.clear_note();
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
    app.note(Severity::Info, "building + broadcasting…");
    ctx.rt.spawn(async move {
        let (wallet, daemon, tip) = {
            let sh = shared.lock().unwrap();
            (sh.wallet.clone(), sh.daemon.clone(), sh.tip)
        };
        let (Some(wallet), Some(daemon)) = (wallet, daemon) else {
            shared.lock().unwrap().say(Severity::Err, "no wallet/daemon");
            return;
        };
        let mut w = wallet.lock().await;
        match build_and_send(&daemon, &mut w, &dest, c.amount, tip).await {
            Ok(res) => {
                let _ = save(&w);
                shared.lock().unwrap().say(
                    Severity::Ok,
                    format!(
                        "sent {} ({} inputs of {}, tx {})",
                        wallet::format_xmr(c.amount),
                        res.n_inputs,
                        wallet::format_xmr(res.inputs_sum),
                        hex::encode(res.tx_hash)
                    ),
                );
            }
            Err(e) => {
                shared.lock().unwrap().say(Severity::Err, format!("send failed: {e}"));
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
                Ok(()) => (Severity::Ok, "wallet saved".to_string()),
                Err(e) => (Severity::Err, format!("save: {e}")),
            };
            shared.lock().unwrap().say(msg.0, msg.1);
        }
    });
}

// --- swap ---------------------------------------------------------------

fn trocador_client(app: &App) -> swap::Trocador {
    swap::Trocador::new(app.swap.trocador_key.clone(), app.swap.markup.clone())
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
            .quote(&from, &to, swap::ticker_net(&from), swap::ticker_net(&to), amount)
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
                swap::ticker_net(&from),
                swap::ticker_net(&to),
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
        sh.daemon_status = daemon::ConnStatus::Connecting;
        sh.daemon_error.clear();
        sh.say(
            Severity::Info,
            format!("launching embedded cuprate ({network}, ~200GB mainnet)…"),
        );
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
                    let mut sh = shared.lock().unwrap();
                    sh.daemon_status = daemon::ConnStatus::Failed;
                    sh.daemon_error = short_error(&e.to_string());
                    sh.say(Severity::Err, format!("local launch: {e}"));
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
                        sh.daemon_status = daemon::ConnStatus::Ready;
                        sh.daemon_error.clear();
                        sh.say(Severity::Ok, format!("local node up, tip {tip}"));
                        sh.bump_gen()
                    };
                    tokio::spawn(scan_loop(shared.clone(), daemon, gen));
                }
                Err(e) => {
                    let mut sh = shared.lock().unwrap();
                    sh.daemon_status = daemon::ConnStatus::Failed;
                    sh.daemon_error = short_error(&e.to_string());
                    sh.say(Severity::Err, format!("local tip: {e}"));
                }
            }
        }
        Err(e) => {
            let mut sh = shared.lock().unwrap();
            sh.daemon_status = daemon::ConnStatus::Failed;
            sh.daemon_error = short_error(&e.to_string());
            sh.say(Severity::Err, format!("local rpc: {e}"));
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
