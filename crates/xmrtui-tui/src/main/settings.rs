use super::*;

/// `~/.xmrtui/theme`: the last palette chosen, one name, no config file to
/// parse. A theme is a preference, not state — a missing or unreadable
/// file just means the default.
pub(super) fn theme_path() -> std::path::PathBuf {
    xmrtui_core::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".xmrtui")
        .join("theme")
}

pub(super) fn fee_path() -> std::path::PathBuf {
    xmrtui_core::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".xmrtui")
        .join("fee")
}

/// The priority chosen last time, `normal` if none was ever chosen. A
/// wallet's fee preference is not a property of the wallet file: it
/// belongs to the person, so it lives beside the theme.
pub(super) fn load_fee_level() -> FeeLevel {
    let Ok(name) = std::fs::read_to_string(fee_path()) else {
        return FeeLevel::default();
    };
    FeeLevel::from_name(name.trim()).unwrap_or_default()
}

pub(super) fn save_fee_level(level: FeeLevel) {
    let path = fee_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, level.name());
}

pub(super) fn fiat_path() -> std::path::PathBuf {
    xmrtui_core::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".xmrtui")
        .join("fiat")
}

pub(super) fn fiat_favorites_path() -> std::path::PathBuf {
    fiat_path().with_file_name("fiat-favorites")
}

/// The currencies pinned to the top of `/fiat`, one code per line. A
/// currency this build no longer quotes is dropped rather than kept as a
/// row that cannot be selected, and anything unparsable is skipped: a
/// stray line is not a reason to start without a list.
pub(super) fn load_fiat_favorites() -> Vec<&'static str> {
    let Ok(text) = std::fs::read_to_string(fiat_favorites_path()) else {
        return Vec::new();
    };
    let mut out: Vec<&'static str> = Vec::new();
    for line in text.lines() {
        if let Some(code) = price::currency(line.trim()) {
            if !out.contains(&code) {
                out.push(code);
            }
        }
    }
    out
}

pub(super) fn save_fiat_favorites(codes: &[&'static str]) {
    let path = fiat_favorites_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut text = codes.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    let _ = std::fs::write(&path, text);
}

/// The currency chosen last time. A first run quotes USD: a price in the
/// title is the default view, and `/set fiat off` is how someone opts
/// out of the request — `off` and an unknown word both read as no poll.
pub(super) fn load_fiat() -> Option<String> {
    match std::fs::read_to_string(fiat_path()) {
        Ok(name) => price::currency(name.trim()).map(str::to_string),
        Err(_) => Some("usd".to_string()),
    }
}

pub(super) fn node_path() -> std::path::PathBuf {
    xmrtui_core::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".xmrtui")
        .join("node")
}

/// The daemon that last answered on `network`, from a file of
/// `<network> <url>` rows. A host is public, so this is a preference like
/// the theme, not wallet state; a row that does not parse is skipped
/// rather than failing startup.
pub(super) fn node_row(text: &str, network: &str) -> Option<String> {
    text.lines()
        .filter_map(|line| line.split_once(' '))
        .rfind(|(net, url)| *net == network && !url.trim().is_empty())
        .map(|(_, url)| url.trim().to_string())
}

/// The file with `network` set to `url`, other networks' rows kept: a
/// stagenet host is meaningless on mainnet, so each network remembers its
/// own instead of one row being overwritten every switch.
pub(super) fn node_rows(text: &str, network: &str, url: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        match line.split_once(' ') {
            Some((net, _)) if net == network => {}
            Some(_) => {
                out.push_str(line);
                out.push('\n');
            }
            None => {}
        }
    }
    out.push_str(network);
    out.push(' ');
    out.push_str(url);
    out.push('\n');
    out
}

pub(super) fn load_node(network: &str) -> Option<String> {
    let text = std::fs::read_to_string(node_path()).ok()?;
    node_row(&text, network)
}

pub(super) fn save_node(network: &str, url: &str) {
    // A URL with a space or newline in it would not survive a reload.
    // Refusing quietly is right: the connection itself still works, and
    // nothing on screen asked for the file.
    if url.is_empty() || url.split_whitespace().count() != 1 {
        return;
    }
    let path = node_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::write(&path, node_rows(&text, network, url));
}

pub(super) fn local_path() -> std::path::PathBuf {
    xmrtui_core::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".xmrtui")
        .join("local")
}

/// `on` / `off`, and nothing else. An absent file is `None`: this machine
/// never chose, so whether to start is decided by the chain on disk.
pub(super) fn local_pref(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

pub(super) fn local_auto_on() -> Option<bool> {
    std::fs::read_to_string(local_path())
        .ok()
        .and_then(|text| local_pref(&text))
}

pub(super) fn save_local_auto(on: bool) {
    let path = local_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, if on { "on\n" } else { "off\n" });
}

/// A local start is the choice that makes it preferred from then on, but
/// only when the choice was never made: an explicit `/set local off` is
/// not undone by one manual start.
pub(super) fn mark_local_used() {
    if !local_path().exists() {
        save_local_auto(true);
    }
}

/// Whether this unlock should start the local node.
///
/// `forced` (`--local-node`) wins. `disabled` (`--no-local-node`) and a
/// session stop (`x` on `/local`) lose to nothing. An explicit `off`
/// keeps it off. Otherwise local is preferred when the node this network
/// was last on is the local one (`saved_local`: the previous node must be
/// reconnected and only the child can answer) or when its chain is
/// already on disk (`has_chain`). A machine that has never run it stays
/// remote-only, because a 200–300 GB mainnet sync is a choice.
pub(super) fn local_auto_plan(
    forced: bool,
    disabled: bool,
    pref: Option<bool>,
    declined: bool,
    saved_local: bool,
    has_chain: bool,
) -> bool {
    if forced {
        return true;
    }
    if disabled || declined || pref == Some(false) {
        return false;
    }
    saved_local || pref == Some(true) || has_chain
}

pub(super) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Fetch one quote and keep it only if the currency is still the wanted
/// one: a `/set fiat` typed while the request was in flight must not land
/// a euro rate under a dollar label. Failure is deliberately silent —
/// a price is a nicety, and the last quote (if any) stays on screen with
/// its age rather than being replaced by an error. Returns whether the
/// fetch produced a quote so the worker can reset or back off its retry.
pub(super) async fn refresh_price(shared: Arc<Mutex<Shared>>, currency: String) -> bool {
    let Ok(quote) = price::quote("xmr", &currency).await else {
        return false;
    };
    // Remembered even if the currency changed mid-flight: it is still a
    // valid public quote, and switching back paints it immediately.
    price::remember_quote(&quote);
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    if sh.fiat.as_deref() == Some(currency.as_str()) {
        sh.price = Some(quote);
    }
    true
}

/// Wait before retrying a failed quote: 15s, 30s, 60s, 120s, 240s, then
/// the normal five-minute poll. A transient error recovers quickly without
/// hammering the price API when it is rate-limiting or unreachable.
pub(super) fn price_retry_wait(attempt: u32) -> Duration {
    let secs = 15u64.saturating_mul(1u64 << attempt.min(5));
    Duration::from_secs(secs.min(price::POLL_SECS))
}

/// One worker for the whole process. It re-reads the currency each round,
/// so `/set fiat` changes what is polled without stacking a second task;
/// with no currency it makes no request at all. A currency change wakes
/// it immediately instead of waiting out the current sleep, and a failure
/// retries with exponential backoff rather than waiting the full poll.
pub(super) fn spawn_price_poll(ctx: &Ctx) {
    let shared = ctx.shared.clone();
    let stop = ctx.stop.clone();
    let wake = ctx.price_wake.clone();
    ctx.rt.spawn(async move {
        let mut failures: u32 = 0;
        loop {
            let wanted = shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .fiat
                .clone();
            let wait = match wanted {
                Some(currency) => {
                    if refresh_price(shared.clone(), currency).await {
                        failures = 0;
                        Duration::from_secs(price::POLL_SECS)
                    } else {
                        let w = price_retry_wait(failures);
                        failures = failures.saturating_add(1);
                        w
                    }
                }
                None => {
                    failures = 0;
                    Duration::from_secs(price::POLL_SECS)
                }
            };
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = wake.notified() => {}
                // Quitting should not wait out a five-minute sleep.
                _ = stop.wait() => return,
            }
        }
    });
}

/// How long a failed historical price request waits before the frame
/// loop tries again: one fetch covers the whole list, and a failing
/// price API must not turn into a request per frame.
pub(super) const HIST_FETCH_BACKOFF: Duration = Duration::from_secs(300);

/// Keep the activity list's historical fiat prices in step with the
/// wallet: one range request per currency covering every known block
/// time. Skipped when fiat is off, when the series already covers the
/// history, or while a recent attempt covers the same range.
pub(super) fn ensure_hist_prices(ctx: &Ctx, app: &App) {
    let currency = match ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .fiat
        .clone()
    {
        Some(c) => c,
        None => return,
    };
    let mut bounds: Option<(u64, u64)> = None;
    for h in &app.view.history {
        if h.pending() || h.time == 0 {
            continue;
        }
        bounds = Some(match bounds {
            Some((lo, hi)) => (lo.min(h.time), hi.max(h.time)),
            None => (h.time, h.time),
        });
    }
    let Some((min_t, max_t)) = bounds else {
        return;
    };
    // Pad by a day on each side so the nearest point is always inside
    // the range, even for a transaction mined just after midnight UTC.
    let from = (min_t / 86_400).saturating_sub(1) * 86_400;
    let to = (max_t / 86_400 + 2) * 86_400;
    let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
    if sh
        .hist_prices
        .get(&currency)
        .is_some_and(|s| s.covers(&currency, from, to))
    {
        return;
    }
    // Instant cache hit: derive from cached USD history + FX table with
    // zero network requests so switching `/fiat` repaints on the same frame.
    if let Some(cached) = price::cached_historical_series(&currency, from, to) {
        sh.hist_prices.insert(currency, Arc::new(cached));
        return;
    }
    if let Some((c, f, t, at)) = &sh.hist_fetch {
        if *c == currency {
            // One is still in flight, or a failed attempt covers this
            // same range and its backoff has not run out.
            if at.elapsed() < Duration::from_secs(30) {
                return;
            }
            if *f <= from && *t >= to && at.elapsed() < HIST_FETCH_BACKOFF {
                return;
            }
        }
    }
    sh.hist_fetch = Some((currency.clone(), from, to, Instant::now()));
    drop(sh);
    let shared = ctx.shared.clone();
    let cur = currency;
    ctx.rt.spawn(async move {
        if let Ok(points) = price::historical_series(&cur, from, to).await {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.hist_prices.insert(
                cur.clone(),
                Arc::new(price::HistSeries {
                    currency: cur,
                    from,
                    to,
                    points,
                }),
            );
        }
    });
}

/// `/fiat [code|name|off]` and `/set fiat <value>`: what the title bar
/// quotes. The moment it changes, the old quote is dropped — a rate in
/// another currency is worse than a blank, and it would sit there
/// labelled as the new one. No argument opens the list of currencies, so
/// nobody has to know a code to pick one, and nothing is chosen until
/// Enter — the file is never rewritten by a question.
pub(super) fn fiat_cmd(ctx: &Ctx, app: &mut App, value: Option<&str>) {
    let Some(value) = value else {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        // An off quote opens on the currency `f` would bring back, so the
        // list starts where a choice left off rather than at the top.
        let at = sh.fiat.clone().or_else(|| sh.fiat_last.clone());
        drop(sh);
        app.open_fiat_picker(at.as_deref());
        return;
    };
    let path = fiat_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if value.eq_ignore_ascii_case("off") {
        {
            let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.fiat = None;
            sh.price = None;
        }
        let _ = std::fs::write(&path, "off");
        ctx.price_wake.notify_one();
        toast(ctx, "fiat off — no price requests");
        return;
    }
    // The price API only answers for the currencies in the table, and it
    // is what says so here: a code it does not quote would poll forever.
    let Some(currency) = price::currency(value) else {
        toast_err(
            ctx,
            "usage: /fiat <code|off> — usd, eur, gbp, jpy, chf, cad, aud, cny, …",
        );
        return;
    };
    {
        // Paint the last known quote for this currency immediately; the
        // worker refreshes it right away instead of leaving the title
        // blank for a network round trip.
        let cached = price::cached_quote(currency);
        let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.price = cached;
        sh.fiat = Some(currency.to_string());
        // Remembered even when this session later turns the quote off, so
        // the `f` key has something to come back to.
        sh.fiat_last = Some(currency.to_string());
    }
    let _ = std::fs::write(&path, currency);
    ctx.price_wake.notify_one();
    toast(ctx, quoting(currency));
}

/// `/stealth [on|off]`, and the command behind the `s` key.
///
/// A bare `/stealth` answers instead of flipping: `s` is the toggle, and a
/// command that silently reverses itself is how a screen ends up hidden
/// at the moment somebody is trying to show it.
pub(super) fn stealth_cmd(ctx: &Ctx, app: &mut App, arg: Option<&str>) {
    let want = match arg.map(|a| a.trim().to_lowercase()).as_deref() {
        None | Some("") => {
            toast(
                ctx,
                if app.stealth {
                    "stealth on — amounts, balances and addresses hidden"
                } else {
                    "stealth off — s hides amounts, balances and addresses"
                },
            );
            return;
        }
        Some("on") | Some("hide") => true,
        Some("off") | Some("show") => false,
        Some(_) => {
            toast_err(ctx, "usage: /stealth [on|off]");
            return;
        }
    };
    if app.stealth == want {
        toast(
            ctx,
            if want {
                "stealth is already on"
            } else {
                "stealth is already off"
            },
        );
        return;
    }
    let msg = app.toggle_stealth();
    toast(ctx, msg);
}

/// `f`: the quote on or off, one key.
///
/// Off is this session only — the file keeps the currency, so pressing it
/// again quotes the same one and a keystroke never rewrites a preference.
/// `/fiat off` is the way to make it stick. Nothing is fetched while it is
/// off, which is the point: the request is what a price API learns.
pub(super) fn toggle_fiat(ctx: &Ctx, app: &mut App) {
    let now = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .fiat
        .clone();
    match now {
        Some(_) => {
            {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.fiat = None;
                sh.price = None;
            }
            ctx.price_wake.notify_one();
            toast(ctx, "fiat off — f brings it back, /fiat off keeps it off");
        }
        None => {
            let code = lock_shared(&ctx.shared)
                .fiat_last
                .clone()
                .unwrap_or_else(|| "usd".to_string());
            fiat_cmd(ctx, app, Some(&code));
        }
    }
}

/// `fiat CAD — quoting XMR/CAD (Canadian dollar)`. The code is what the
/// title prints, so it is the one thing spelled in full; the name is how
/// someone confirms they typed the currency they meant.
pub(super) fn quoting(currency: &str) -> String {
    let code = currency.to_uppercase();
    format!(
        "fiat {code} — quoting XMR/{code} ({})",
        price::name(currency)
    )
}

pub(super) fn load_theme() {
    let Ok(name) = std::fs::read_to_string(theme_path()) else {
        return;
    };
    theme::set(&name);
}

/// Remember the palette for the next launch. One name, nothing else.
pub(super) fn save_theme(name: &str) {
    let path = theme_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, name);
}

/// `/themes` (or `/theme` with no name) opens the picker. Every style is
/// built from `theme::palette()` at draw time, so walking the list
/// recolours the app on the next frame — nothing is cached and no restart
/// is needed. A name skips the walk for people who already know.
pub(super) fn theme_cmd(ctx: &Ctx, app: &mut App, name: Option<String>) {
    match name.as_deref().map(str::trim) {
        None | Some("") | Some("all") | Some("list") => {
            app.open_theme_picker();
            toast(ctx, "themes — ↑↓ previews live, enter keeps, esc cancels");
        }
        Some(name) => match theme::set(name) {
            Some(chosen) => {
                save_theme(chosen);
                toast(ctx, format!("theme: {chosen}"));
            }
            None => toast_err(ctx, format!("no theme \"{name}\" — /theme opens the list")),
        },
    }
}

/// `p` in the fiat list: keep the highlighted currency near the top, or
/// stop keeping it there. Written out immediately: a pin that only lives
/// until the app closes is a pin nobody uses twice.
pub(super) fn pin_fiat(ctx: &Ctx, app: &mut App) {
    let Some((code, pinned)) = app.toggle_fiat_favorite() else {
        return;
    };
    save_fiat_favorites(&app.fiat_favorites);
    if pinned {
        toast(ctx, format!("{code} pinned above the rest"));
    } else {
        toast(ctx, format!("{code} unpinned"));
    }
}

/// `s` / the hint button: the same list in a different order. Nothing is
/// fetched, because a sort is not a quote.
pub(super) fn sort_fiat(ctx: &Ctx, app: &mut App) {
    if let Some(alpha) = app.toggle_fiat_sort() {
        toast(
            ctx,
            if alpha {
                "fiat list: code A–Z"
            } else {
                "fiat list: dollar and pins first"
            },
        );
    }
}

/// Enter in the fiat list: the highlighted currency becomes the quote.
/// The list closes first, so a failed poll cannot leave a modal open over
/// the message that explains it.
pub(super) fn fiat_enter(ctx: &Ctx, app: &mut App) {
    if let Some(code) = app.take_fiat_picker() {
        fiat_cmd(ctx, app, Some(code));
    }
}

/// Enter in the picker: the previewed palette becomes the setting.
pub(super) fn keep_theme(ctx: &Ctx, app: &mut App) {
    if let Some(name) = app.take_theme_picker() {
        save_theme(name);
        toast(
            ctx,
            format!("theme: {name} ({}/{})", theme::position(), theme::count()),
        );
    }
}

/// The node list: from `/nodes` or from a click on a node row. One
/// function so the two doors land in the same state.
pub(super) fn open_node_list(app: &mut App) {
    app.lock_pane = Some(Pane::Node);
    app.focus = None;
    app.node_sel = 0;
}

// --- unlock -----------------------------------------------------------

/// Put the unlock card on screen in `mode`, with the caret on the first
/// field that mode needs.
pub(super) fn open_unlock_form(app: &mut App, mode: tui::UnlockMode) {
    app.unlock_mode = mode;
    app.form_open = true;
    app.lock_pane = None;
    app.pane = Pane::Balance;
    app.clear_note();
    app.focus = Some(match mode {
        tui::UnlockMode::Restore => tui::Focus::USeed,
        _ => tui::Focus::UName,
    });
}

/// Put the open-wallet picker on screen, with `name` typed if given.
/// Shared by `/open` on the lock screen and while another wallet is open:
/// the form is the same either way.
pub(super) fn open_wallet_picker(app: &mut App, name: Option<String>) {
    open_unlock_form(app, tui::UnlockMode::Open);
    app.refresh_wallets();
    // An explicit `/open name` wins over the highlight. A name with no
    // file stays typed so Enter can report it missing instead of opening
    // something else.
    if let Some(name) = name {
        app.u_name = name;
    }
    if let Some(i) = app.wallet_files.iter().position(|n| *n == app.u_name) {
        app.wallet_sel = i;
    }
    app.focus = Some(if app.wallet_files.is_empty() {
        tui::Focus::UName
    } else {
        tui::Focus::UPassword
    });
}

/// `/open` while a wallet is already open: drop it (saving first, the
/// same release `/close` uses) and put the picker up for another. The
/// seed gate still wins: an unbacked-up seed must not leave the screen.
pub(super) fn switch_wallet(ctx: &Ctx, app: &mut App, name: Option<String>) {
    if seed_gate_holds(app) {
        toast_err(ctx, "back up the seed first — /open waits");
        return;
    }
    let old = release_wallet(ctx, true);
    app.close_wallet(old);
    open_wallet_picker(app, name);
}

/// `r` on the shelf: the old name is the argument already, so only the new
/// one is typed. The command line is the editor for it — the same
/// `/rename` handler applies the rules, then the password card confirms.
pub(super) fn rename_shelf_wallet(app: &mut App) {
    let Some(name) = app.wallet_files.get(app.wallet_sel).cloned() else {
        app.note(Severity::Err, "no wallet to rename — c creates one");
        return;
    };
    app.note(Severity::Info, format!("rename {name} to…"));
    app.prompt = format!("/rename {name} ");
    app.menu_sel = 0;
}

/// `d` on the shelf: the highlight is the subject, and the password card
/// is the confirmation — the same card a typed `/rm` opens, so either way
/// the file password has to be entered before the keys are gone.
pub(super) fn delete_shelf_wallet(app: &mut App) {
    let Some(name) = app.wallet_files.get(app.wallet_sel).cloned() else {
        app.note(Severity::Err, "no wallet to delete — c creates one");
        return;
    };
    wallet_delete(app, Some(name));
}

/// Why the name on the form is not available, said once so Tab and submit
/// do not word the same conflict differently.
pub(super) fn say_name_taken(app: &mut App) {
    let name = app.u_name.trim().to_string();
    app.focus = Some(tui::Focus::UName);
    app.note(
        Severity::Err,
        format!("{name} already exists — /open it, or pick another name"),
    );
}
