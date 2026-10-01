//! Render tests: the chrome and panes are layout, so layout is testable.
//!
//! `TestBackend` gives a real frame buffer, which is also the only
//! screenshot that works headless — run with `--nocapture` to see
//! exactly what a terminal would show.

use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};

use crate::tui::{App, Focus, HistoryRow, Pane, WalletView};

/// Draw `app` at `w`x`h` and return the frame as text.
fn draw(app: &App, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).expect("terminal");
    term.draw(|f| app.draw(f)).expect("draw");
    buffer_text(term.backend().buffer())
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

fn unlocked() -> App {
    let mut app = App::new();
    app.unlocked = true;
    app.view = WalletView {
        loaded: true,
        address: "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQ2rS4tU6vW9xY".to_string(),
        balance: 14_483_100_000_000,
        unlocked: 2_000_000_000_000,
        scanned: 2_845_100,
        tip: 2_845_102,
        history: vec![
            HistoryRow {
                kind: '+',
                height: 2_845_098,
                amount: 2_000_000_000_000,
                tx_hash: "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90"
                    .to_string(),
                label: "received".to_string(),
            },
            HistoryRow {
                kind: '-',
                height: 2_840_010,
                amount: 500_000_000_000,
                tx_hash: "0f9e8d7c6b5a493827160f5e4d3c2b1a09f8e7d6c5b4a39281706f5e4d3c2b1a0"
                    .to_string(),
                label: "spent".to_string(),
            },
        ],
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
    assert!(!out.contains("syncing"), "nothing syncs without a wallet:\n{out}");
    assert!(out.contains("tip 2,845,102"), "tip still shown:\n{out}");
    assert!(!out.contains("scanned"), "no phantom scanned 0:\n{out}");
    // A real tip plus an open wallet is the only thing that earns a
    // percentage.
    app.unlocked = true;
    let out = draw(&app, 100, 40);
    let title = out.lines().next().unwrap().to_string();
    assert!(title.contains("syncing 99%"), "real progress:\n{title}");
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
    assert!(out.contains("2,845,098"), "grouped height:\n{out}");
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
    let real = xmrtui_core::wallet::OpenWallet::new(keys, monero_address::Network::Mainnet, 0).address();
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
    // The full hash is the point of the detail view.
    assert!(out.contains("a1b2c3d4e5f6071829"), "full hash:\n{out}");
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
    app.show_tx = true;
    println!("\n=== TX DETAIL ===\n{}", draw(&app, 100, 24));
    app.show_tx = false;
    app.set_pane(Pane::Receive);
    println!("\n=== RECEIVE ===\n{}", draw(&app, 100, 24));
    app.set_pane(Pane::Swap);
    println!("\n=== SWAP ===\n{}", draw(&app, 100, 24));
    app.set_pane(Pane::Node);
    println!("\n=== NODE ===\n{}", draw(&app, 100, 24));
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
    let mut restore = App::new();
    restore.unlock_mode = crate::tui::UnlockMode::Restore;
    restore.u_seed = "washing thirsty occur lectures tuesday fainted toxic adapt abnormal \
        memoir nylon mostly building shrugged online ember northern ruby woes dauntless boil \
        family illness inroads northern"
        .to_string();
    restore.focus = Some(Focus::USeed);
    println!(
        "\n=== RESTORE (100x24, long seed) ===\n{}",
        draw(&restore, 100, 24)
    );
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
        assert!(!out.contains("connect: refused"), "clear empties the log:\n{out}");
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
        assert_eq!(app.node_sel, 8, "end slams to the last");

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
        app.pending_backup = Some("one two three".to_string());
        press(&ctx, &mut app, KeyCode::Char('3'));
        assert_eq!(app.pane, Pane::Balance, "pane switch is blocked");
        assert_eq!(app.prompt, "", "keystrokes are swallowed");
        press(&ctx, &mut app, KeyCode::Enter);
        assert!(app.pending_backup.is_none(), "enter acknowledges");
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
        assert_eq!(crate::pick_node_url(&app), Some(want));
        // A stale custom value with no focus must not shadow the pick.
        // This was the localhost bug: every pick dialled 127.0.0.1.
        app.node_url = "http://127.0.0.1:18081".to_string();
        app.focus = None;
        let want = xmrtui_core::nodes::for_network_idx(app.network_idx)[1].url();
        assert_eq!(crate::pick_node_url(&app), Some(want));
        // Focused custom field with text wins.
        app.focus = Some(Focus::NodeUrl);
        assert_eq!(
            crate::pick_node_url(&app),
            Some("http://127.0.0.1:18081".to_string())
        );
        // Focused but empty falls back to the list.
        app.node_url.clear();
        let want = xmrtui_core::nodes::for_network_idx(app.network_idx)[1].url();
        assert_eq!(crate::pick_node_url(&app), Some(want));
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
}
