use super::*;

impl App {
    /// The highest-priority modal overlay currently open, if any.
    /// Wallet-scoped overlays are ignored while locked so they can neither
    /// render over nor capture keys from the lock screen.
    #[must_use]
    pub fn active_overlay(&self) -> Option<OverlayKind> {
        if self.unlocked && self.seed_card.is_some() {
            Some(OverlayKind::Seed)
        } else if self.unlocked && self.donate_card.is_some() {
            Some(OverlayKind::Donate)
        } else if self.unlocked && self.request_card.is_some() {
            Some(OverlayKind::Request)
        } else if self.unlocked && self.contact_add.is_some() {
            Some(OverlayKind::ContactAdd)
        } else if self.unlocked && self.contact_picker.is_some() {
            Some(OverlayKind::Contact)
        } else if self.unlocked && self.asset_picker.is_some() {
            Some(OverlayKind::Asset)
        } else if self.unlocked && self.payout_picker.is_some() {
            Some(OverlayKind::Payout)
        } else if self.fiat_picker.is_some() {
            Some(OverlayKind::Fiat)
        } else if self.unlocked && (self.keys_card.is_some() || self.keys_auth.is_some()) {
            Some(OverlayKind::Keys)
        } else if self.unlocked && self.account_picker.is_some() {
            Some(OverlayKind::Account)
        } else if self.lang_picker.is_some() {
            Some(OverlayKind::Lang)
        } else if self.theme_picker.is_some() {
            Some(OverlayKind::Theme)
        } else if self.fee_picker.is_some() {
            Some(OverlayKind::Fee)
        } else if self.network_picker.is_some() {
            Some(OverlayKind::Network)
        } else {
            None
        }
    }

    /// Schedule an OSC 52 clipboard clear in 30 seconds on the event loop.
    pub fn arm_clipboard_clear(&mut self) {
        self.clipboard_clear_at = Some(Instant::now() + Duration::from_secs(30));
    }

    /// Close every modal overlay in one call so opening a new modal cannot
    /// leave a stale one underneath.
    pub fn close_all_overlays(&mut self) {
        self.theme_picker = None;
        self.lang_picker = None;
        self.fee_picker = None;
        self.network_picker = None;
        self.account_picker = None;
        self.keys_auth = None;
        self.keys_card = None;
        self.fiat_picker = None;
        self.contact_add = None;
        self.contact_picker = None;
        self.asset_picker = None;
        self.payout_picker = None;
        self.seed_card = None;
        self.seed_words = None;
        self.request_card = None;
        self.donate_card = None;
        self.pw_change = None;
        self.delete_account_card = None;
        self.wallet_file_card = None;
        self.node_opts = None;
        self.add_node = None;
    }
    pub fn new() -> Self {
        Self {
            unlocked: false,
            should_quit: false,
            pane: Pane::Balance,
            lock_pane: None,
            show_help: false,
            unlock_mode: UnlockMode::Create,
            form_open: false,
            focus: None,
            prompt: String::new(),
            naming: None,
            out_naming: None,
            menu_sel: 0,
            hist_sel: 0,
            hist_sort: HistSort::Date,
            hist_desc: true,
            hist_filter: None,
            show_tx: false,
            stealth: false,
            receive_index: None,
            recv_amount: None,
            quote_sel: 0,
            node_sel: 0,
            node_net: None,
            theme_picker: None,
            lang_picker: None,
            fee_picker: None,
            network_picker: None,
            account_picker: None,
            keys_auth: None,
            keys_card: None,
            debug_drawer: false,
            fiat_picker: None,
            contacts: Vec::new(),
            contact_picker: None,
            contact_add: None,
            asset_picker: None,
            payout_picker: None,
            swap_assets: swap::builtin_assets(),
            swap_assets_fetched: false,
            swap_sell_price: None,
            send_fiat_price: None,
            fiat_favorites: Vec::new(),
            pw_change: None,
            seed_card: None,
            delete_account_card: None,
            wallet_file_card: None,
            seed_words: None,
            request_card: None,
            donate_card: None,
            add_node: None,
            wallet_files: Vec::new(),
            wallet_sel: 0,
            u_name: "main".to_string(),
            u_password: Zeroizing::new(String::new()),
            u_passphrase: Zeroizing::new(String::new()),
            u_seed: Zeroizing::new(String::new()),
            u_height: String::new(),
            u_daemon: String::new(),
            network_idx: 0,
            s_addr: String::new(),
            s_amount: String::new(),
            s_from: String::new(),
            s_multi: false,
            s_rows: vec![SendRow::default()],
            sweeping: false,
            sweep_below: None,
            sweep_tx: None,
            s_row: 0,
            out_sel: 0,
            out_picked: std::collections::HashSet::new(),
            send_confirm: None,
            s_password: zeroize::Zeroizing::new(String::new()),
            send_prebuilt: None,
            fee_level: wallet::FeeLevel::default(),
            swap: SwapState {
                from: "btc".to_string(),
                to: "xmr".to_string(),
                ..Default::default()
            },
            node_url: String::new(),
            daemon: DaemonState::default(),
            node_health: Vec::new(),
            node_testing: false,
            tor: tor::mode(),
            tor_state: TorState::default(),
            local_running: false,
            local_child: false,
            local_service_active: false,
            local_tip: None,
            local_error: None,
            local_up: None,
            local_info: None,
            local_rate: 0.0,
            local_log: Vec::new(),
            local_service: local::ServiceState::default(),
            bootstrap_status: String::new(),
            bootstrap_ticket: None,
            miner_running: false,
            miner_pool: None,
            miner_threads: 0,
            miner_height: None,
            miner_difficulty: 0,
            miner_reward: 0,
            miner_hashrate: 0.0,
            miner_hashes: 0,
            miner_total_hashes: 0,
            miner_found: 0,
            miner_rejected: 0,
            miner_templates: 0,
            miner_phase: String::new(),
            miner_last_block: None,
            miner_seed_height: 0,
            miner_seed_hash: [0; 32],
            miner_reserved_offset: 0,
            miner_prev_hash: [0; 32],
            miner_elapsed: Duration::ZERO,
            miner_template_elapsed: Duration::ZERO,
            miner_workers_alive: 0,
            miner_error: None,
            node_opts: None,
            logo: None,
            logo_sm: None,
            last_input: Instant::now(),
            lock_after: LOCK_AFTER,
            paid: None,
            sound: true,
            local_auto: None,
            chime: false,
            send_chime: false,
            notify_paid: None,
            paid_row: None,
            view: WalletView::default(),
            swap_paid_for: None,
            pending_backup: None,
            clipboard_clear_at: None,
            backup_passphrase: false,
            log: Vec::new(),
            log_scroll: 0,
            hold_scroll: Default::default(),
            hold_rows: Default::default(),
            status: Status {
                text: String::new(),
                sev: Severity::Info,
                at: None,
                last: String::new(),
            },
            note: None,
            born: Instant::now(),
            scan_rate: ScanRate::default(),
            hits: RefCell::new(Vec::new()),
        }
    }

    /// Feed one reading of the scan cursor in, and store the speed and
    /// the time left on the view the chrome reads. Called from
    /// `refresh_view` once per frame the wallet lock is free.
    pub fn observe_scan(&mut self, phase: ScanPhase, done: u64, total: u64) {
        self.scan_rate.sample(Instant::now(), phase, done);
        let rate = self.scan_rate.per_sec;
        self.view.rate = if rate > RATE_FLOOR { rate } else { 0.0 };
        self.view.rate_known = self.scan_rate.measured;
        let left = total.saturating_sub(done);
        self.view.eta = if self.view.rate > 0.0 && left > 0 {
            Some(Duration::from_secs((left as f64 / rate).ceil() as u64))
        } else {
            None
        };
    }

    /// Measured speed and time left for the footer.
    /// `stalled` while a scan has not moved yet — a hidden zero reads as
    /// a missing feature. Empty once the wallet is caught up. An ETA is
    /// still only shown after a real measurement.
    pub(super) fn sync_status(&self) -> Option<String> {
        let v = &self.view;
        if !self.unlocked || v.tip == 0 {
            return None;
        }
        if !v.partial && v.scanned > v.tip {
            return None;
        }
        // No measurement yet is not a stall: the first second of a restore
        // used to be labelled as one, which read as a broken sync.
        if v.rate <= 0.0 && !v.rate_known {
            return None;
        }
        let mut s = if v.rate > 0.0 {
            rate_text(v.rate)
        } else {
            "stalled".to_string()
        };
        if let Some(eta) = v.eta {
            let _ = write!(s, "  ·  eta {}", eta_text(eta));
        }
        let _ = write!(s, "  ·  scanned {}", theme::num(v.scanned));
        Some(s)
    }

    /// How long ago the node's height was read. `None` until one answers.
    pub(super) fn tip_age(&self) -> Option<Duration> {
        self.view.tip_seen.map(|t| t.elapsed())
    }

    /// Whether the tip is recent enough to mean the chain head.
    ///
    /// Being past a tip is only half of "synced": against a height that
    /// was read long ago, `scanned > tip` is true forever while the chain
    /// has moved on. A claim about the head has to include the asking.
    pub fn tip_fresh(&self) -> bool {
        matches!(self.tip_age(), Some(age) if age <= TIP_FRESH)
    }

    /// Age in the chrome's own shorthand: `40s`, `4m`, `2h`.
    pub(super) fn tip_age_text(&self) -> Option<String> {
        let secs = self.tip_age()?.as_secs();
        Some(if secs < 60 {
            format!("{secs}s")
        } else if secs < 3600 {
            format!("{}m", secs / 60)
        } else {
            format!("{}h", secs / 3600)
        })
    }

    pub fn network_name(&self) -> &'static str {
        ["Mainnet", "Stagenet", "Testnet"][self.network_idx.min(2)]
    }

    /// The rows the node list shows: the whole catalogue, or the one
    /// network `node_net` names.
    pub fn node_rows(&self) -> Vec<(usize, &'static nodes::Remote)> {
        nodes::all(self.network_idx, self.node_net).collect()
    }

    /// The local child runs on the open network only, so a filter for
    /// another one leaves its row out rather than offer a node for a chain
    /// the list is not showing.
    pub fn local_row_shown(&self) -> bool {
        match self.node_net {
            Some(net) => net.min(2) == self.network_idx.min(2),
            None => true,
        }
    }

    /// `n` in the node list: all → mainnet → stagenet → testnet → all. The
    /// highlight returns to the top because the rows under it are different
    /// rows now.
    pub fn cycle_node_net(&mut self) {
        self.node_net = match self.node_net {
            None => Some(0),
            Some(0) => Some(1),
            Some(1) => Some(2),
            _ => None,
        };
        self.node_sel = 0;
    }

    // -- messages --------------------------------------------------------

    /// Parse a send-form amount, which may be fiat (`$50`, `50 USD`)
    /// when a quote is loaded. Plain numbers are XMR exactly as before;
    /// a fiat-looking amount with no quote is refused here so the form
    /// can say why, instead of `not a number`.
    /// Pick the right XMR/fiat quote for a typed `/send` amount: prefers the
    /// main `xmr_price` when its currency matches, otherwise falls back to
    /// `send_fiat_price` (fetched on demand for `10 cad`, `15 usd`, `€20`, etc.).
    pub fn send_quote_for(&self, text: &str) -> Option<&price::Price> {
        let typed_ccy = price::detect_currency(text);
        if let Some(p) = self.view.xmr_price.as_ref() {
            if typed_ccy.is_none_or(|c| p.currency.eq_ignore_ascii_case(c)) {
                return Some(p);
            }
        }
        if let Some(p) = self.send_fiat_price.as_ref() {
            if typed_ccy.is_none_or(|c| p.currency.eq_ignore_ascii_case(c)) {
                return Some(p);
            }
        }
        None
    }

    pub fn parse_send_amount(text: &str, quote: Option<&price::Price>) -> Result<u64, String> {
        match quote {
            Some(p) => p.parse_amount(text),
            None if price::Price::looks_fiat(text) => {
                Err("fiat amount with no quote loaded — /fiat usd first, or type XMR".to_string())
            }
            None => wallet::parse_xmr(text),
        }
    }

    /// Parse the swap form's amount, in the *sell* coin's units.
    ///
    /// A plain number is that coin, exactly as typing it today. A fiat
    /// amount (`$50`, `50 USD`) converts through the on-screen XMR
    /// quote — but only when the coin being sold *is* XMR: the app has
    /// no BTC/USD feed, and a guessed cross-rate would quote a trade
    /// the user never asked for. Selling anything else with a fiat
    /// amount is refused naming the reason, and a fiat amount with no
    /// quote loaded is refused like the send form refuses it.
    /// Parse the swap form's amount, in the *sell* coin's units, for any
    /// sell ticker. Uses the on-screen XMR quote when selling XMR, 1:1 USD
    /// for USD stablecoins, or the cached sell-coin quote when available.
    pub fn parse_swap_amount_for(
        text: &str,
        sell_ticker: &str,
        sell_quote: Option<&(String, price::Price)>,
        xmr_quote: Option<&price::Price>,
    ) -> Result<f64, String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(0.0);
        }
        if !price::Price::looks_fiat(text) {
            return text.parse::<f64>().map_err(|_| "not a number".to_string());
        }
        let typed_ccy = price::detect_currency(text);
        if let Some((ticker, p)) = sell_quote {
            if ticker.eq_ignore_ascii_case(sell_ticker)
                && typed_ccy.is_none_or(|c| p.currency.eq_ignore_ascii_case(c))
            {
                return p.parse_coin_amount(text);
            }
        }
        if sell_ticker.eq_ignore_ascii_case("xmr") {
            if let Some(p) = xmr_quote {
                if typed_ccy.is_none_or(|c| p.currency.eq_ignore_ascii_case(c)) {
                    let pico = p.parse_amount(text)?;
                    return Ok(pico as f64 / wallet::PICO as f64);
                }
            }
            if let Some(ccy) = typed_ccy {
                return Err(format!(
                    "fetching XMR/{} price — press enter to quote, or type XMR",
                    ccy.to_uppercase()
                ));
            }
            return Err(
                "fiat amount with no quote loaded — /fiat usd first, or type XMR".to_string(),
            );
        }
        if price::is_usd_stablecoin(sell_ticker) && typed_ccy == Some("usd") {
            let usd = price::Price {
                currency: "usd".to_string(),
                per_xmr: 1.0,
                at: 0,
            };
            if let Ok(units) = usd.parse_coin_amount(text) {
                return Ok(units);
            }
        }
        if price::coingecko_id(sell_ticker).is_some() {
            let ccy = typed_ccy.unwrap_or("usd").to_uppercase();
            Err(format!(
                "fetching {}/{ccy} price — press enter to quote, or type the coin amount",
                sell_ticker.to_uppercase()
            ))
        } else {
            Err(format!(
                "no fiat price feed for {} — type the coin amount",
                sell_ticker.to_uppercase()
            ))
        }
    }

    #[cfg(test)]
    pub fn parse_swap_amount(
        text: &str,
        sell_xmr: bool,
        quote: Option<&price::Price>,
    ) -> Result<f64, String> {
        let text = text.trim();
        if text.is_empty() {
            // Zero, so callers keep saying "enter an amount first"
            // rather than calling an empty field malformed.
            return Ok(0.0);
        }
        if !price::Price::looks_fiat(text) {
            // Plain number in the sell coin's units (or an error naming
            // itself, via the f64 parse below).
            return text.parse::<f64>().map_err(|_| "not a number".to_string());
        }
        if !sell_xmr {
            return Err(
                "a fiat amount needs the XMR price of what you're selling — flip the pair, or type the coin amount"
                    .to_string(),
            );
        }
        match quote {
            Some(p) => {
                let pico = p.parse_amount(text)?;
                Ok(pico as f64 / wallet::PICO as f64)
            }
            None => {
                Err("fiat amount with no quote loaded — /fiat usd first, or type XMR".to_string())
            }
        }
    }

    /// Immediate status, always shown (command feedback, startup gfx).
    /// An incoming payment reached the screen. The footer states the
    /// amount, the hero flashes it, and the bell rings once unless it is
    /// off — three signals because any one of them is easy to miss.
    pub fn on_paid(&mut self, amount: u64, at: Instant) {
        if amount == 0 {
            return;
        }
        self.paid = Some((amount, at));
        self.flash(
            Severity::Ok,
            &format!("+{} XMR received", format_xmr_short(amount)),
        );
        self.chime |= self.sound;
        if self.sound {
            self.notify_paid = Some(amount);
        }
    }

    /// A send left the app. The footer already names the tx and the fee;
    /// the tick is the part you hear without looking at it. Broadcast is
    /// the moment, not confirmation: a block is minutes later, the person
    /// has moved on, and a cue then reads as a payment arriving.
    pub fn on_sent(&mut self) {
        self.send_chime |= self.sound;
    }

    /// Point the alert at the row it is about: the newest receive as the
    /// scan appended it. Cleared with the flash, so no row is left lit.
    pub fn note_paid_row(&mut self, rows: &[HistoryRow]) {
        if self.paid_flash().is_none() {
            self.paid_row = None;
        } else if self.paid_row.is_none() {
            self.paid_row = rows
                .iter()
                .rev()
                .find(|r| r.kind == '+')
                .map(|r| r.tx_hash.clone());
        }
    }

    /// The payment alert as it stands right now: the amount and whether
    /// this blink is the bright half. `None` once it has faded, which is
    /// also what tells the hero to use its ordinary border.
    pub fn paid_flash(&self) -> Option<(u64, bool)> {
        let (amount, at) = self.paid?;
        let age = at.elapsed();
        if age >= PAID_SHOW {
            return None;
        }
        let bright =
            age < PAID_BLINK_UNTIL && (age.as_millis() / PAID_BLINK.as_millis()).is_multiple_of(2);
        Some((amount, bright))
    }

    pub fn flash(&mut self, sev: Severity, msg: &str) {
        self.status.text = msg.to_string();
        self.status.sev = sev;
        self.status.at = if msg.is_empty() {
            None
        } else {
            Some(Instant::now())
        };
        self.status.last = msg.to_string();
        if !msg.is_empty() {
            self.push_log(sev, msg);
        }
    }

    pub(super) fn push_log(&mut self, sev: Severity, msg: &str) {
        self.log.push(LogLine {
            at: clock(),
            sev,
            text: msg.to_string(),
        });
        if self.log.len() > LOG_MAX {
            self.log.remove(0);
        }
    }

    pub fn clear_log(&mut self) {
        self.log.clear();
        self.log_scroll = 0;
    }

    /// Status pushed by the worker through the shared notice channel.
    /// Only a *change* is shown, otherwise the same line re-arms its own
    /// timer every frame and never expires.
    pub fn shared_notice(&mut self, sev: Severity, msg: &str) {
        if msg != self.status.last {
            self.flash(sev, msg);
        }
    }

    /// Persistent in-pane message (form errors, stage hints).
    pub fn note(&mut self, sev: Severity, msg: impl Into<String>) {
        self.note = Some((sev, msg.into()));
    }

    pub fn clear_note(&mut self) {
        self.note = None;
    }

    pub fn note_get(&self) -> Option<(Severity, &str)> {
        self.note.as_ref().map(|(s, t)| (*s, t.as_str()))
    }

    pub(super) fn status_line(&self) -> Line<'static> {
        let mut spans = Vec::new();
        let show = self
            .status
            .at
            .map(|t| t.elapsed() < Duration::from_secs(STATUS_SECS))
            .unwrap_or(false)
            && (!self.stealth || self.status.text.starts_with("stealth"));
        if show && !self.status.text.is_empty() {
            let s = &self.status;
            spans.push(Span::raw(" "));
            spans.push(Span::styled(s.sev.glyph().to_string(), s.sev.style()));
            spans.push(Span::styled(format!(" {} ", s.text), s.sev.style()));
        }
        // A notice expires after six seconds; the scan does not. The
        // speed and ETA ride on the same row so that watching a restore
        // does not depend on a message arriving.
        if let Some(sync) = self.sync_status() {
            spans.push(if spans.is_empty() {
                Span::raw(" ")
            } else {
                Span::styled(" · ", theme::rule())
            });
            spans.push(Span::styled(sync, theme::muted()));
        }
        Line::from(spans)
    }

    // -- navigation ------------------------------------------------------

    pub fn set_pane(&mut self, p: Pane) {
        self.pane = p;
        self.lock_pane = None;
        self.form_open = false;
        self.focus = None;
        self.show_tx = false;
        self.send_confirm = None;
        zeroize::Zeroize::zeroize(&mut *self.s_password);
        self.send_prebuilt = None;
        if self.pane != Pane::Send {
            // The batch form belongs to that pane; the next send starts
            // as the one-recipient form unless asked otherwise.
            self.sweeping = false;
            self.sweep_below = None;
            self.sweep_tx = None;
            self.s_multi = false;
            self.s_rows.clear();
            self.s_rows.push(SendRow::default());
            self.s_row = 0;
        }
        self.clear_note();
        self.naming = None;
        self.out_naming = None;
        self.prompt.clear();
        self.menu_sel = 0;
    }

    /// Step through the 8 tab-bar panes (`dir = 1` forward, `-1` backward),
    /// wrapping around at both ends.
    pub fn cycle_pane(&mut self, dir: i32) {
        const TABS: [Pane; 8] = [
            Pane::Balance,
            Pane::Send,
            Pane::Receive,
            Pane::Swap,
            Pane::Outputs,
            Pane::Node,
            Pane::Local,
            Pane::Miner,
        ];
        let next = match TABS.iter().position(|&p| p == self.pane) {
            Some(i) => TABS[(i as i32 + dir).rem_euclid(TABS.len() as i32) as usize],
            None => {
                if dir >= 0 {
                    TABS[0]
                } else {
                    TABS[TABS.len() - 1]
                }
            }
        };
        self.set_pane(next);
    }

    /// Lock the wallet. The caller has already dropped the wallet and
    /// its keys from `Shared`; this is the half that must not survive in
    /// the UI: an address, a balance, a half-typed send, a swap trade
    /// with a deposit address in it, and the log that named them. The
    /// name is kept so the unlock form is one password away from the
    /// same wallet.
    pub fn lock(&mut self, name: Option<String>) {
        self.unlocked = false;
        // Drop every modal overlay (including `/keys`, pickers, node opts,
        // password change, seed, and wallet/account confirmation cards) so
        // no secret or wallet-scoped overlay can survive over the lock screen.
        self.close_all_overlays();
        self.show_help = false;
        self.out_picked.clear();
        self.paid = None;
        self.paid_row = None;
        self.notify_paid = None;
        self.chime = false;
        self.send_chime = false;
        self.view = WalletView::default();
        self.send_confirm = None;
        zeroize::Zeroize::zeroize(&mut *self.s_password);
        self.send_prebuilt = None;
        self.s_addr.clear();
        self.s_amount.clear();
        self.s_from.clear();
        self.sweeping = false;
        self.sweep_below = None;
        self.sweep_tx = None;
        self.s_multi = false;
        self.s_rows = vec![SendRow::default()];
        self.s_row = 0;
        self.receive_index = None;
        self.recv_amount = None;
        self.hist_filter = None;
        self.show_tx = false;
        self.swap.rate = None;
        self.swap.trade = None;
        self.swap.message.clear();
        self.swap_paid_for = None;
        self.pane = Pane::Balance;
        self.lock_pane = None;
        // The form is open and already in open mode: the one thing a
        // lock should ask for is the password, not a choice of screen.
        self.unlock_mode = UnlockMode::Open;
        self.form_open = true;
        self.focus = Some(Focus::UPassword);
        self.naming = None;
        self.out_naming = None;
        self.prompt.clear();
        self.menu_sel = 0;
        self.clear_note();
        // Dropped whole rather than filtered for addresses: every line
        // here was written by a screen that may have named one, and a
        // filter that misses a format is a leak. The log is a session
        // diary, not a record.
        self.log.clear();
        self.status.text.clear();
        self.status.last.clear();
        zeroize::Zeroize::zeroize(&mut *self.u_password);
        zeroize::Zeroize::zeroize(&mut *self.u_passphrase);
        zeroize::Zeroize::zeroize(&mut *self.u_seed);
        self.u_daemon = self.node_url.clone();
        // The shelf behind the form is what a fresh start would show, so
        // a wallet created or renamed in this session is already on it.
        self.refresh_wallets();
        if let Some(name) = name {
            // The wallet that was open wins over the shelf's first row:
            // locking asks for that wallet's password, not for a choice.
            if let Some(i) = self.wallet_files.iter().position(|n| *n == name) {
                self.wallet_sel = i;
            }
            self.u_name = name;
        }
    }

    /// Close the wallet and return to the wallet list. Same scrubbing as
    /// [`lock`](Self::lock), but no unlock form is left up: the next step
    /// is picking a wallet from the shelf, not typing the same one's
    /// password.
    pub fn close_wallet(&mut self, name: Option<String>) {
        self.lock(name);
        self.form_open = false;
        self.unlock_mode = UnlockMode::Create;
        self.focus = None;
        self.u_name.clear();
    }

    // -- batch send ------------------------------------------------------

    /// `/password`: ask for the current password, then the new one twice.
    /// The card owns the keyboard until Enter or esc, because a change
    /// that fails has to leave the file as it was and say why.
    pub fn open_password_change(&mut self) {
        self.pw_change = Some(PasswordChange::default());
        self.focus = Some(Focus::PwCurrent);
        self.prompt.clear();
        self.clear_note();
    }

    /// Drop the card and whatever was typed into it.
    pub fn cancel_password_change(&mut self) {
        self.pw_change = None;
        self.focus = None;
        self.clear_note();
    }

    /// `/seed`: ask for the file password before printing the words.
    pub fn open_seed_card(&mut self) {
        self.seed_card = Some(SeedCard::default());
        self.seed_words = None;
        self.focus = Some(Focus::SeedPassword);
        self.prompt.clear();
        self.clear_note();
    }

    /// Show the words the password was given for. The password itself has
    /// done its job and is dropped rather than kept beside the seed.
    pub fn show_seed(&mut self, words: Zeroizing<String>) {
        if let Some(card) = self.seed_card.as_mut() {
            zeroize::Zeroize::zeroize(&mut *card.password);
        }
        self.seed_words = Some(words);
        self.focus = None;
        self.clear_note();
    }

    /// Drop the card, the words and the typed password.
    pub fn cancel_seed_card(&mut self) {
        self.seed_card = None;
        self.seed_words = None;
        self.focus = None;
        self.clear_note();
    }

    /// `/keys`: ask for the file password before revealing private view/spend keys.
    pub fn open_keys_card(&mut self) {
        self.keys_auth = Some(KeysAuth::default());
        self.keys_card = None;
        self.focus = Some(Focus::KeysPassword);
        self.prompt.clear();
        self.clear_note();
    }

    /// Show the keys after password verification succeeds, zeroizing the
    /// typed password.
    pub fn show_keys(&mut self, card: KeysCard) {
        if let Some(auth) = self.keys_auth.as_mut() {
            zeroize::Zeroize::zeroize(&mut *auth.password);
        }
        self.keys_auth = None;
        self.keys_card = Some(card);
        self.focus = None;
        self.clear_note();
    }

    /// Drop the keys password prompt, the revealed keys, and any note.
    pub fn cancel_keys_card(&mut self) {
        self.keys_auth = None;
        self.keys_card = None;
        self.focus = None;
        self.clear_note();
    }

    /// `/account delete`: ask for the file password before deleting an account.
    pub fn open_delete_account_card(&mut self, account: u32, label: Option<String>) {
        self.account_picker = None;
        self.delete_account_card = Some(DeleteAccountCard {
            account,
            label,
            password: Zeroizing::new(String::new()),
        });
        self.focus = Some(Focus::DeleteAccountPassword);
        self.prompt.clear();
        self.clear_note();
    }

    /// Drop the delete-account confirmation card and its typed password.
    pub fn cancel_delete_account_card(&mut self) {
        self.delete_account_card = None;
        self.focus = None;
        self.clear_note();
    }

    /// `/rm <name>` or `d` on the shelf: ask for the file password before
    /// deleting the wallet file.
    pub fn open_delete_wallet_card(&mut self, name: String) {
        self.open_wallet_file_card(name, WalletFileAction::Delete);
    }

    /// `/rename <old> <new>` or `r` on the shelf: ask for the source
    /// wallet's file password before renaming it.
    pub fn open_rename_wallet_card(&mut self, from: String, to: String) {
        self.open_wallet_file_card(from, WalletFileAction::Rename { to });
    }
}
