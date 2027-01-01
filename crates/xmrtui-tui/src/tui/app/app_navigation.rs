use super::*;

impl App {
    /// `↑↓` / page. The palette owns the arrows while it is open,
    /// otherwise they move the current pane's selection.
    pub fn nav(&mut self, delta: i32) {
        if self.network_picker.is_some() {
            self.network_picker_move(delta);
            return;
        }
        if self.fee_picker.is_some() {
            self.fee_picker_move(delta);
            return;
        }
        if self.theme_picker.is_some() {
            self.theme_picker_move(delta);
            return;
        }
        if self.menu_open() {
            self.menu_move(delta);
            return;
        }
        match self.lock_pane {
            Some(Pane::Node) => {
                // The filtered curated remotes, plus the local row when
                // it belongs to what is shown.
                let n = self.node_rows().len() + usize::from(self.local_row_shown());
                self.node_sel = clamp(self.node_sel as i32 + delta, n);
            }
            _ if !self.unlocked => {
                // The /open picker owns the arrows while its form is up;
                // with no form, the welcome list is what they walk.
                if self.form_open {
                    if self.unlock_mode == UnlockMode::Open {
                        self.select_wallet(delta);
                    }
                } else {
                    self.wallet_sel =
                        clamp(self.wallet_sel as i32 + delta, self.wallet_files.len());
                }
            }
            _ => match self.pane {
                Pane::Balance => {
                    let n = self.view.history.len();
                    self.hist_sel = clamp(self.hist_sel as i32 + delta, n);
                }
                Pane::Debug => {
                    // Up sees older lines. delta is negative for Up.
                    if delta < 0 {
                        self.log_scroll =
                            (self.log_scroll + delta.unsigned_abs() as usize).min(self.log.len());
                    } else {
                        self.log_scroll = self.log_scroll.saturating_sub(delta as usize);
                    }
                }
                // On the send `from` field, up/down walks the wallet's
                // subaddresses (all, main, sub 1, …) so the user never has to
                // memorise indices. Checked ahead of `s_multi` so batch sends
                // can pick a source the same way.
                Pane::Send if self.focus == Some(Focus::SFrom) => {
                    self.step_send_source(delta);
                }
                // A batch is edited row by row, so up/down walk the rows
                // instead of leaving the pane.
                Pane::Send if self.s_multi && self.focus.is_some() => {
                    self.s_row = clamp(self.s_row as i32 + delta, self.s_rows.len());
                }
                // On a sell or buy field the arrows walk the chains that
                // ticker is offered on, which is the difference between
                // usdt on tron and usdt on eth.
                Pane::Swap if matches!(self.focus, Some(Focus::SwFrom) | Some(Focus::SwTo)) => {
                    self.step_net(self.focus == Some(Focus::SwFrom), delta);
                }
                // With the payout field focused, the arrows walk the
                // wallet's own addresses instead of the quote list: main,
                // then every subaddress that exists. It is the receive
                // pane's selection, so the two surfaces cannot disagree
                // about which address "receive to" means.
                Pane::Swap
                    if self.focus == Some(Focus::SwPayout)
                        && self.swap.to.eq_ignore_ascii_case("xmr") =>
                {
                    let shown = self.receive_shown() as i32 + delta;
                    let next = clamp(shown, self.view.known as usize + 1);
                    self.receive_index = Some(next as u32);
                    // An address typed here is a different choice; walking
                    // back to one of ours replaces it rather than editing
                    // it a character at a time.
                    self.swap.payout_addr.clear();
                }
                Pane::Swap => {
                    let n = self
                        .swap
                        .rate
                        .as_ref()
                        .map(|r| r.quotes.len().min(6))
                        .unwrap_or(0);
                    self.quote_sel = clamp(self.quote_sel as i32 + delta, n);
                }
                // Same list as the locked picker. Without this arm, `/connect`
                // after `/open` draws the rows but ↑↓ never move the highlight,
                // so Enter can only dial the first row (localhost).
                Pane::Node => {
                    let n = self.node_rows().len() + usize::from(self.local_row_shown());
                    self.node_sel = clamp(self.node_sel as i32 + delta, n);
                }
                Pane::Outputs => {
                    let n = self.view.outputs.len();
                    self.out_sel = clamp(self.out_sel as i32 + delta, n);
                }
                // Main plus every address handed out: up is older, down is
                // newer, and there is nothing past the newest — an address
                // nobody has been given is not worth walking to.
                // PgUp/PgDn/Home/End scroll the holdings by what is on
                // screen; the arrows stay on the address.
                Pane::Receive if delta.unsigned_abs() > 1 => {
                    let step = if delta.abs() > PAGE {
                        delta as isize
                    } else {
                        delta.signum() as isize * self.hold_rows.get() as isize
                    };
                    self.hold_scroll
                        .set(self.hold_scroll.get().saturating_add_signed(step));
                }
                Pane::Receive => self.step_receive(delta),
                _ => {}
            },
        }
    }

    pub fn page(&mut self, dir: i32) {
        self.nav(dir * PAGE);
    }

    pub fn selected_tx(&self) -> Option<&HistoryRow> {
        self.view.history.get(self.hist_sel)
    }

    /// The key images picked on `/outputs`, in a stable order. Zero means
    /// automatic selection, which is what most sends use.
    pub fn picked_key_images(&self) -> Vec<[u8; 32]> {
        let mut picked: Vec<[u8; 32]> = self
            .view
            .outputs
            .iter()
            .filter(|o| self.out_picked.contains(&o.key_image))
            .map(|o| o.key_image)
            .collect();
        picked.sort_unstable();
        picked
    }

    // -- receiving -------------------------------------------------------

    /// Which address the receive pane is on: 0 is the main address, and
    /// `None` follows the newest one that exists.
    pub fn receive_shown(&self) -> u32 {
        self.receive_index
            .unwrap_or(self.view.known)
            .min(self.view.known)
    }

    /// Point the shown receive address at the cached one for the current
    /// selection. Runs even while the wallet lock is busy, so the address
    /// follows the label the moment ↑↓ or `/receive` moves it.
    pub fn sync_receive_address(&mut self) {
        let shown = self.receive_shown() as usize;
        if let Some(addr) = self.view.receive_addresses.get(shown) {
            self.view.receive_address.clone_from(addr);
        }
    }

    /// The address on screen — which is also what `c` copies. Before a
    /// wallet loads there is neither, and the caller gets an empty string
    /// rather than the main address of a wallet that isn't open.
    pub fn shown_address(&self) -> String {
        if self.view.receive_address.is_empty() {
            self.view.address.clone()
        } else {
            self.view.receive_address.clone()
        }
    }

    /// The payment link for the address on screen when an amount was
    /// asked for, which is what the QR encodes and `c` copies: the bare
    /// address when there is no amount, and nothing before a wallet loads
    /// so an empty surface never yields a URL to nowhere.
    pub fn receive_request(&self) -> Option<String> {
        let addr = self.shown_address();
        if addr.is_empty() {
            return None;
        }
        Some(wallet::payment_uri(&addr, self.recv_amount))
    }

    /// The same `main` / `sub 3` label the activity list uses, so a
    /// payment can be matched to the address that holds it.
    pub fn receive_label(&self) -> String {
        let index = Some((0, self.receive_shown()));
        wallet::sub_label_named(
            index,
            index
                .and_then(|i| self.view.labels.get(&i))
                .map(String::as_str),
        )
    }

    /// `^A` on the swap pane: the `receive to` field shows either the
    /// name this wallet keeps for the address or the address itself. A
    /// name is easier to check against what was intended; the address is
    /// what a receipt has to match. Display only — the payout submitted
    /// is the same address either way.
    pub fn toggle_payout_addr(&mut self) -> String {
        self.swap.show_payout_addr = !self.swap.show_payout_addr;
        if self.swap.show_payout_addr {
            "receive to shows the address — ^a for the label".to_string()
        } else {
            format!(
                "receive to shows {} — ^a for the address",
                self.receive_label()
            )
        }
    }

    /// `/stealth`, `s`: the screen stops naming money. Copying still copies
    /// the real address and sending still sends the real amount — this
    /// changes the picture, never the wallet.
    pub fn toggle_stealth(&mut self) -> String {
        self.stealth = !self.stealth;
        if self.stealth {
            "stealth on — amounts, balances and addresses hidden".to_string()
        } else {
            "stealth off — the wallet is on screen again".to_string()
        }
    }

    /// One amount, as the screen may show it.
    pub(super) fn xmr(&self, pico: u64) -> String {
        if self.stealth {
            HIDDEN.to_string()
        } else {
            format_xmr_short(pico)
        }
    }

    /// One address, as the screen may show it. The send form keeps its
    /// buffer: a mask over a field being edited would hide the address
    /// the person is about to pay.
    pub(super) fn addr<'a>(&self, addr: &'a str) -> Cow<'a, str> {
        if self.stealth {
            Cow::Borrowed(HIDDEN)
        } else {
            Cow::Borrowed(addr)
        }
    }

    // -- ordering --------------------------------------------------------

    /// Put a freshly built activity list in the chosen order.
    ///
    /// `refresh_view` rebuilds the list from the wallet every frame, so
    /// the order is applied here rather than stored. The highlight is
    /// pinned to the selected transaction's hash across the reorder: the
    /// list should move under the cursor, not the cursor move to another
    /// payment because the rows moved around it.
    pub fn order_history(&mut self, rows: &mut [HistoryRow]) {
        let keep = self
            .view
            .history
            .get(self.hist_sel)
            .map(|h| h.tx_hash.clone());
        // A pending send is the newest thing that happened, even though
        // it has no time yet: putting it at the bottom of a newest-first
        // list is how a payment someone just made looks missing.
        let at = |r: &HistoryRow| if r.pending() { u64::MAX } else { r.time };
        match self.hist_sort {
            HistSort::Date => rows.sort_by(|a, b| {
                at(b)
                    .cmp(&at(a))
                    .then(b.height.cmp(&a.height))
                    .then(a.tx_hash.cmp(&b.tx_hash))
            }),
            HistSort::Amount => rows.sort_by(|a, b| {
                b.amount
                    .cmp(&a.amount)
                    .then(b.time.cmp(&a.time))
                    .then(a.tx_hash.cmp(&b.tx_hash))
            }),
            // Worth per row uses its own block-time rate, so it is not
            // the amount order any more: rows with no price sort last.
            HistSort::Fiat => rows.sort_by(|a, b| {
                let key = |r: &HistoryRow| r.fiat_value;
                match (key(a), key(b)) {
                    (Some(x), Some(y)) => y.partial_cmp(&x).unwrap_or(std::cmp::Ordering::Equal),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }
                .then(b.amount.cmp(&a.amount))
                .then(b.time.cmp(&a.time))
                .then(a.tx_hash.cmp(&b.tx_hash))
            }),
            HistSort::Address => rows.sort_by(|a, b| {
                a.sub_label()
                    .cmp(&b.sub_label())
                    .then(b.time.cmp(&a.time))
                    .then(a.tx_hash.cmp(&b.tx_hash))
            }),
            HistSort::Direction => rows.sort_by(|a, b| {
                b.kind
                    .cmp(&a.kind)
                    .then(b.time.cmp(&a.time))
                    .then(a.tx_hash.cmp(&b.tx_hash))
            }),
        }
        if !self.hist_desc {
            rows.reverse();
        }
        if let Some(hash) = keep {
            if let Some(i) = rows.iter().position(|r| r.tx_hash == hash) {
                self.hist_sel = i;
            }
        }
        self.hist_sel = self.hist_sel.min(rows.len().saturating_sub(1));
    }

    /// Take the wallet's rows as the activity list, applying `/find`.
    ///
    /// A filter narrows the view, not the wallet, so the unfiltered count
    /// is kept for the card's `N of M`. The selection follows the
    /// transaction, not the row number: a filter that leaves the selected
    /// row visible must not jump to whichever row now sits at that index.
    /// When the row is gone the detail view has nothing left to describe,
    /// so it closes rather than describing an invisible row.
    pub fn set_history(&mut self, rows: Vec<HistoryRow>) {
        self.view.history_total = rows.len();
        let query = self.hist_filter.clone().unwrap_or_default();
        if query.trim().is_empty() {
            self.view.history = rows;
            self.hist_sel = self.hist_sel.min(self.view.history.len().saturating_sub(1));
            return;
        }
        let keep = rows.get(self.hist_sel).map(|h| h.tx_hash.clone());
        let kept: Vec<HistoryRow> = rows
            .into_iter()
            .filter(|h| history_matches(h, &query))
            .collect();
        self.hist_sel = match keep {
            Some(hash) => match kept.iter().position(|r| r.tx_hash == hash) {
                Some(i) => i,
                None => {
                    self.show_tx = false;
                    0
                }
            },
            None => 0,
        };
        self.hist_sel = self.hist_sel.min(kept.len().saturating_sub(1));
        if kept.is_empty() {
            self.show_tx = false;
        }
        self.view.history = kept;
    }

    /// Click on a column header: order by that column, and clicking the
    /// column already in use flips the direction.
    pub fn sort_by(&mut self, key: HistSort) {
        if self.hist_sort == key {
            self.hist_desc = !self.hist_desc;
        } else {
            self.hist_sort = key;
            self.hist_desc = true;
        }
    }

    /// `/sort` with no column steps to the next one; a named direction
    /// changes only the direction.
    pub fn sort_cmd(&mut self, key: Option<HistSort>, desc: Option<bool>) -> String {
        match key {
            Some(k) => {
                self.hist_sort = k;
                if desc.is_none() {
                    self.hist_desc = true;
                }
            }
            None if desc.is_none() => self.hist_sort = self.hist_sort.next(),
            None => {}
        }
        if let Some(d) = desc {
            self.hist_desc = d;
        }
        format!(
            "activity order: {} {}",
            self.hist_sort.label(),
            if self.hist_desc { "↓" } else { "↑" }
        )
    }

    // -- pointer ---------------------------------------------------------

    /// Record a clickable rect for this frame.
    pub(super) fn hit(&self, rect: Rect, hit: Hit) {
        self.hits.borrow_mut().push((rect, hit));
    }

    /// What the pointer is over. Later hits win: a modal is drawn after
    /// the pane underneath it, so the topmost thing under the cursor is
    /// the one that answers.
    pub fn hit_at(&self, col: u16, row: u16) -> Option<Hit> {
        let at = Position::new(col, row);
        self.hits
            .borrow()
            .iter()
            .rev()
            .find(|(r, _)| r.contains(at))
            .map(|(_, h)| *h)
    }

    /// Resolve a left click at `(col, row)`.
    ///
    /// Everything that only moves the app's own state happens here;
    /// anything that needs the event loop (running a command, dialling a
    /// node, saving a theme) is returned as an intent. Both input paths
    /// end in the same state changes, so a click cannot do something the
    /// keyboard cannot.
    pub fn click(&mut self, col: u16, row: u16) -> Option<Click> {
        match self.hit_at(col, row)? {
            Hit::Menu(i) => {
                self.menu_sel = i;
                Some(Click::Menu)
            }
            Hit::Theme(i) => Some(Click::Theme(i)),
            Hit::Lang(i) => Some(Click::Lang(i)),
            Hit::Fee(i) => Some(Click::Fee(i)),
            Hit::Network(i) => Some(Click::Network(i)),
            Hit::Account(i) => Some(Click::Account(i)),
            Hit::Fiat(i) => {
                self.fiat_picker_goto(i);
                Some(Click::Fiat(i))
            }
            Hit::FiatSort => Some(Click::FiatSort),
            Hit::FiatPin => Some(Click::FiatPin),
            Hit::FiatStar(i) => {
                // The star pins the row under the pointer, not whichever
                // row was highlighted before the click.
                self.fiat_picker_goto(i);
                Some(Click::FiatPin)
            }
            Hit::NodeList => Some(Click::NodeList),
            Hit::Node(i) => {
                self.node_sel = i;
                Some(Click::Node)
            }
            Hit::Tab(p) => {
                self.set_pane(p);
                None
            }
            Hit::Asset(i) => {
                self.asset_picker_goto(i);
                Some(Click::Asset)
            }
            Hit::Payout(i) => {
                self.payout_picker_goto(i);
                Some(Click::Payout)
            }
            Hit::SendSource(i) => {
                self.select_send_source(i);
                None
            }
            Hit::HistorySort(key) => {
                self.sort_by(key);
                None
            }
            Hit::HistoryRow(i) => {
                // First click moves the highlight; clicking the row that
                // is already highlighted opens it, the way Enter does. A
                // stray click then cannot hide the list.
                let again = self.hist_sel == i && !self.show_tx && self.prompt.trim().is_empty();
                self.hist_sel = i;
                if again && !self.view.history.is_empty() {
                    self.show_tx = true;
                }
                None
            }
        }
    }

    /// Wheel over the open `/` palette scrolls its commands; otherwise
    /// over the dashboard it walks the activity list, over the debug
    /// console it walks the log, and over receive it walks subaddresses.
    pub fn wheel(&mut self, up: bool) {
        if self.menu_open() {
            self.menu_move(if up { -1 } else { 1 });
            return;
        }
        match self.pane {
            Pane::Balance if self.unlocked && !self.show_tx => {
                let n = self.view.history.len();
                let d = if up { -1 } else { 1 };
                self.hist_sel = clamp(self.hist_sel as i32 + d, n);
            }
            Pane::Debug => {
                if up {
                    self.log_scroll = (self.log_scroll + 1).min(self.log.len());
                } else {
                    self.log_scroll = self.log_scroll.saturating_sub(1);
                }
            }
            // Same walk as the arrows on the receive pane, so a wheel over
            // the address reaches the older ones too.
            Pane::Receive => {
                let shown = self.receive_shown() as i32 + if up { -1 } else { 1 };
                let next = clamp(shown, self.view.known as usize + 1);
                self.receive_index = Some(next as u32);
            }
            Pane::Send if self.focus == Some(Focus::SFrom) => {
                self.step_send_source(if up { -1 } else { 1 });
            }
            _ => {}
        }
    }

    /// Click on a theme row: preview it, the same as walking to it.
    pub fn theme_picker_goto(&mut self, i: usize) {
        let Some(mut picker) = self.theme_picker.take() else {
            return;
        };
        picker.sel = i.min(theme::count().saturating_sub(1));
        theme::select(picker.sel);
        self.theme_picker = Some(picker);
    }

    /// Reload the /open picker. Keeps the current name when it still
    /// names a file, otherwise the highlight — and the name field with
    /// it — lands on the first file.
    pub fn refresh_wallets(&mut self) {
        self.wallet_files = wallet::list_wallets();
        self.wallet_sel = self
            .wallet_files
            .iter()
            .position(|n| *n == self.u_name)
            .unwrap_or(0);
        self.sync_wallet_name();
    }

    /// The name in a create or restore form already belongs to a file.
    /// Asked as the name field is left, not at submit: a wallet file holds
    /// someone's keys, so the name is settled before a password and a seed
    /// are typed into a form that cannot go through.
    pub fn unlock_name_taken(&self) -> bool {
        matches!(self.unlock_mode, UnlockMode::Create | UnlockMode::Restore)
            && self.form_open
            && self.wallet_files.iter().any(|n| *n == self.u_name.trim())
    }

    /// Enter on the welcome list: unlock the highlighted wallet. The name
    /// field is filled rather than skipped, because the password form is
    /// the one place an unlock starts — and the only thing left to type is
    /// the password. Returns false when there is nothing to open.
    pub fn pick_wallet(&mut self) -> bool {
        let Some(name) = self
            .wallet_files
            .get(
                self.wallet_sel
                    .min(self.wallet_files.len().saturating_sub(1)),
            )
            .cloned()
        else {
            return false;
        };
        self.u_name = name;
        zeroize::Zeroize::zeroize(&mut *self.u_password);
        self.unlock_mode = UnlockMode::Open;
        self.form_open = true;
        self.focus = Some(Focus::UPassword);
        true
    }

    /// Move the /open highlight and keep the name field on it, so what
    /// Enter submits is always what the highlight shows.
    pub fn select_wallet(&mut self, delta: i32) {
        self.wallet_sel = clamp(self.wallet_sel as i32 + delta, self.wallet_files.len());
        self.sync_wallet_name();
    }

    pub(super) fn sync_wallet_name(&mut self) {
        if self.unlock_mode == UnlockMode::Open {
            if let Some(name) = self.wallet_files.get(self.wallet_sel) {
                self.u_name = name.clone();
            }
        }
    }

    // -- palette ---------------------------------------------------------

    pub fn menu_open(&self) -> bool {
        self.naming.is_none() && self.out_naming.is_none() && self.prompt.starts_with('/')
    }

    // -- naming ----------------------------------------------------------

    /// `r` on the receive pane: edit the label in place, prefilled so it
    /// can be corrected rather than retyped. The text is the prompt
    /// buffer, but no command is parsed while `naming` is set.
    pub fn begin_name(&mut self, index: u32, current: Option<&str>) {
        self.naming = Some(index);
        self.prompt = current.unwrap_or("").to_string();
        self.focus = None;
        self.menu_sel = 0;
    }

    /// esc: the wallet never saw the text, so nothing has to be undone.
    pub fn cancel_name(&mut self) {
        self.naming = None;
        self.prompt.clear();
        self.menu_sel = 0;
    }

    /// Enter: hand back the subaddress and what was typed. Empty text is
    /// the clear, the same as a bare `/name`.
    pub fn take_name(&mut self) -> Option<(u32, String)> {
        let index = self.naming.take()?;
        let text = std::mem::take(&mut self.prompt);
        self.menu_sel = 0;
        Some((index, text))
    }

    /// `r` on `/outputs`: edit the coin's name in place, prefilled so a
    /// typo is corrected rather than retyped. Same buffer discipline as
    /// the subaddress label: Enter is the save, esc throws the text away.
    pub fn begin_output_name(&mut self, key_image: [u8; 32], current: Option<&str>) {
        self.out_naming = Some(key_image);
        self.prompt = current.unwrap_or("").to_string();
        self.focus = None;
        self.menu_sel = 0;
    }

    pub fn cancel_output_name(&mut self) {
        self.out_naming = None;
        self.prompt.clear();
        self.menu_sel = 0;
    }

    pub fn take_output_name(&mut self) -> Option<([u8; 32], String)> {
        let key_image = self.out_naming.take()?;
        let text = std::mem::take(&mut self.prompt);
        self.menu_sel = 0;
        Some((key_image, text))
    }

    pub fn menu_matches(&self) -> Vec<&cmd::MenuItem> {
        let q = self.prompt.strip_prefix('/').unwrap_or("").trim();
        cmd::filter_menu(q, self.unlocked)
    }

    pub fn menu_move(&mut self, delta: i32) {
        let n = self.menu_matches().len();
        if n == 0 {
            self.menu_sel = 0;
            return;
        }
        if delta.abs() == 1 {
            self.menu_sel = (self.menu_sel as i32 + delta).rem_euclid(n as i32) as usize;
        } else {
            self.menu_sel = clamp(self.menu_sel as i32 + delta, n);
        }
    }

    // -- themes ----------------------------------------------------------

    /// Open `/themes` on the palette in use: the first frame of the picker
    /// is the app as it already looks, so no highlight lies about what is
    /// applied.
    pub fn open_account_picker(&mut self, rows: Vec<AccountRow>, active: u32) {
        let sel = rows.iter().position(|r| r.index == active).unwrap_or(0);
        self.account_picker = Some(AccountPicker { sel, rows });
    }

    pub fn account_picker_move(&mut self, delta: i32) {
        let Some(p) = self.account_picker.as_mut() else {
            return;
        };
        // Last row is "+ new account".
        let total = p.rows.len() + 1;
        p.sel = (p.sel as i32 + delta).clamp(0, total.saturating_sub(1) as i32) as usize;
    }

    pub fn account_picker_goto(&mut self, idx: usize) {
        let Some(p) = self.account_picker.as_mut() else {
            return;
        };
        if idx <= p.rows.len() {
            p.sel = idx;
        }
    }

    /// Returns `Some(Some(index))` to switch to an existing account, or
    /// `Some(None)` to create a new account.
    pub fn take_account_picker(&mut self) -> Option<Option<u32>> {
        let p = self.account_picker.take()?;
        Some(p.rows.get(p.sel).map(|r| r.index))
    }

    pub fn selected_account_picker(&self) -> Option<u32> {
        let p = self.account_picker.as_ref()?;
        p.rows.get(p.sel).map(|r| r.index)
    }

    pub fn cancel_account_picker(&mut self) {
        self.account_picker = None;
    }

    pub fn open_lang_picker(&mut self) {
        let cur = crate::i18n::current() as usize;
        self.lang_picker = Some(LangPicker {
            sel: cur,
            original: cur,
        });
    }

    pub fn lang_picker_move(&mut self, delta: i32) {
        let Some(p) = self.lang_picker.as_mut() else {
            return;
        };
        let n = crate::i18n::ALL.len();
        p.sel = (p.sel as i32 + delta).clamp(0, n.saturating_sub(1) as i32) as usize;
        crate::i18n::set(crate::i18n::ALL[p.sel]);
    }

    pub fn lang_picker_goto(&mut self, idx: usize) {
        let Some(p) = self.lang_picker.as_mut() else {
            return;
        };
        if idx < crate::i18n::ALL.len() {
            p.sel = idx;
            crate::i18n::set(crate::i18n::ALL[p.sel]);
        }
    }

    pub fn take_lang_picker(&mut self) -> Option<crate::i18n::Lang> {
        let p = self.lang_picker.take()?;
        let lang = crate::i18n::ALL
            .get(p.sel)
            .copied()
            .unwrap_or(crate::i18n::Lang::En);
        crate::i18n::set(lang);
        Some(lang)
    }

    pub fn cancel_lang_picker(&mut self) {
        if let Some(p) = self.lang_picker.take() {
            let orig = crate::i18n::ALL
                .get(p.original)
                .copied()
                .unwrap_or(crate::i18n::Lang::En);
            crate::i18n::set(orig);
        }
    }

    pub fn open_theme_picker(&mut self) {
        let i = theme::current();
        self.theme_picker = Some(ThemePicker { sel: i, origin: i });
        // The picker owns the keyboard now; leaving `/themes` in the
        // prompt would make the next Enter run the command again.
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    /// Walk the list with the whole app as the preview.
    pub fn theme_picker_move(&mut self, delta: i32) {
        let Some(mut picker) = self.theme_picker.take() else {
            return;
        };
        let n = theme::count().max(1) as i32;
        picker.sel = (picker.sel as i32 + delta).rem_euclid(n) as usize;
        theme::select(picker.sel);
        self.theme_picker = Some(picker);
    }

    /// `esc`: the palettes walked past on the way are not the user's
    /// choice, so put back the one that was running.
    pub fn cancel_theme_picker(&mut self) {
        if let Some(picker) = self.theme_picker.take() {
            theme::select(picker.origin);
        }
    }

    /// Close the picker and return the palette to keep.
    pub fn take_theme_picker(&mut self) -> Option<&'static str> {
        let picker = self.theme_picker.take()?;
        theme::at(picker.sel).map(|p| p.name)
    }

    // -- fee priority ----------------------------------------------------

    /// Open `/fee` on the priority in force: walking the list previews it
    /// on the send pane, Enter keeps it and esc puts the old one back.
    pub fn open_fee_picker(&mut self) {
        let cur = wallet::FeeLevel::ALL
            .iter()
            .position(|l| *l == self.fee_level)
            .unwrap_or(1);
        self.fee_picker = Some(FeePicker {
            sel: cur,
            origin: cur,
        });
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    pub fn fee_picker_move(&mut self, delta: i32) {
        let Some(p) = self.fee_picker.as_mut() else {
            return;
        };
        let n = wallet::FeeLevel::ALL.len();
        p.sel = (p.sel as i32 + delta).clamp(0, n.saturating_sub(1) as i32) as usize;
        let idx = p.sel;
        self.fee_level = wallet::FeeLevel::ALL[idx];
    }

    pub fn fee_picker_goto(&mut self, idx: usize) {
        let Some(p) = self.fee_picker.as_mut() else {
            return;
        };
        if idx < wallet::FeeLevel::ALL.len() {
            p.sel = idx;
            self.fee_level = wallet::FeeLevel::ALL[idx];
        }
    }

    /// Close the picker and return the priority to keep.
    pub fn take_fee_picker(&mut self) -> Option<wallet::FeeLevel> {
        let p = self.fee_picker.take()?;
        let level = wallet::FeeLevel::ALL
            .get(p.sel)
            .copied()
            .unwrap_or_default();
        self.fee_level = level;
        Some(level)
    }

    /// `esc`: a priority walked past on the way is not the user's choice,
    /// so put the one that was running back.
    pub fn cancel_fee_picker(&mut self) {
        if let Some(p) = self.fee_picker.take() {
            self.fee_level = wallet::FeeLevel::ALL
                .get(p.origin)
                .copied()
                .unwrap_or_default();
        }
    }

    // -- network ---------------------------------------------------------

    /// Open `/network` on the network in force: walking previews the
    /// choice, Enter keeps it and esc puts the old network back.
    pub fn open_network_picker(&mut self) {
        let cur = self.network_idx.min(2);
        self.network_picker = Some(NetworkPicker {
            sel: cur,
            origin: cur,
        });
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    pub fn network_picker_move(&mut self, delta: i32) {
        let Some(p) = self.network_picker.as_mut() else {
            return;
        };
        p.sel = (p.sel as i32 + delta).clamp(0, 2) as usize;
        let idx = p.sel;
        self.network_idx = idx;
    }

    pub fn network_picker_goto(&mut self, idx: usize) {
        let Some(p) = self.network_picker.as_mut() else {
            return;
        };
        if idx <= 2 {
            p.sel = idx;
            self.network_idx = idx;
        }
    }

    /// Close the picker and return `(chosen, original)` networks.
    pub fn take_network_picker(&mut self) -> Option<(usize, usize)> {
        let p = self.network_picker.take()?;
        let chosen = p.sel.min(2);
        self.network_idx = chosen;
        Some((chosen, p.origin.min(2)))
    }

    /// `esc`: put back the network the picker opened on.
    pub fn cancel_network_picker(&mut self) {
        if let Some(p) = self.network_picker.take() {
            self.network_idx = p.origin.min(2);
        }
    }

    // -- fiat ------------------------------------------------------------
}
