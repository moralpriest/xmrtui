use super::*;

impl App {
    pub(super) fn open_wallet_file_card(&mut self, name: String, action: WalletFileAction) {
        self.wallet_file_card = Some(WalletFileCard {
            name,
            action,
            password: Zeroizing::new(String::new()),
        });
        self.focus = Some(Focus::WalletFilePassword);
        self.prompt.clear();
        self.menu_sel = 0;
        self.clear_note();
    }

    /// Drop the wallet-file confirmation card and its typed password.
    pub fn cancel_wallet_file_card(&mut self) {
        self.wallet_file_card = None;
        self.focus = None;
        self.clear_note();
    }

    /// `/request` or `a`: the amount and the address in one card, with
    /// the QR previewed from what has been typed so far. The amount is
    /// prefilled from the current request (or the typed argument), so
    /// reopening to tweak a digit is not retyping.
    pub fn open_request_card(&mut self, amount: Option<&str>) {
        let amount = amount
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.recv_amount
                    .filter(|p| *p > 0)
                    .map(wallet::format_xmr_short)
            })
            .unwrap_or_default();
        // After `set_pane`, which drops the focus and any note: the
        // card is what the keys belong to now.
        self.set_pane(Pane::Receive);
        self.request_card = Some(RequestCard { amount });
        self.focus = Some(Focus::ReqAmount);
    }

    /// Close the card without changing the request on the pane.
    pub fn cancel_request_card(&mut self) {
        self.request_card = None;
        self.focus = None;
        self.clear_note();
    }

    /// `/donate [amount]`: the project's address, a QR of it, and how much
    /// to send. The amount is prefilled from the command, so a decided
    /// tip is one key away from the review; Enter there still signs it.
    pub fn open_donate_card(&mut self, amount: Option<&str>) {
        self.donate_card = Some(DonateCard {
            amount: amount
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_default()
                .to_string(),
        });
        self.focus = Some(Focus::DonateAmount);
        self.prompt.clear();
        self.menu_sel = 0;
        self.clear_note();
    }

    pub fn cancel_donate_card(&mut self) {
        self.donate_card = None;
        self.focus = None;
        self.clear_note();
    }

    /// `a` in the Nodes card: a modal form for a custom host and optional
    /// login, so credentials are not typed into the URL field.
    pub fn open_add_node(&mut self) {
        self.add_node = Some(AddNode::default());
        self.focus = Some(Focus::AddNodeUrl);
        self.prompt.clear();
        self.menu_sel = 0;
        self.clear_note();
    }

    pub fn cancel_add_node(&mut self) {
        self.add_node = None;
        self.focus = None;
        self.clear_note();
    }

    /// `↑↓` in the request card: which address the ask is for. Same list
    /// as the receive pane, so the two surfaces cannot disagree.
    pub fn step_receive(&mut self, delta: i32) {
        let shown = self.receive_shown() as i32 + delta.signum();
        let next = clamp(shown, self.view.known as usize + 1);
        self.receive_index = Some(next as u32);
    }

    /// Open the multi-row form (`/send +`). What was typed into the
    /// single form comes with it — a second payee is the usual reason to
    /// be here, not a reason to retype the first.
    pub fn open_multi_send(&mut self) {
        // A batch pays chosen amounts; it is not a sweep and cannot be
        // one, so asking for rows leaves sweep mode.
        self.sweeping = false;
        self.sweep_below = None;
        self.sweep_tx = None;
        if !self.s_multi {
            let first = SendRow {
                addr: self.s_addr.trim().to_string(),
                amount: self.s_amount.trim().to_string(),
            };
            self.s_multi = true;
            // Whatever was typed, plus a blank row: a batch is opened
            // because there is at least one more payee to add.
            self.s_rows = vec![first, SendRow::default()];
            self.s_row = self.s_rows.len() - 1;
        }
        self.focus = Some(Focus::SAddr);
    }

    /// `^A`. A new row goes under the last one, which is where the next
    /// payee is expected; the cursor follows it.
    pub fn add_send_row(&mut self) {
        self.s_rows.push(SendRow::default());
        self.s_row = self.s_rows.len() - 1;
        self.focus = Some(Focus::SAddr);
    }

    /// `^D`. Never removes the last row: an empty form still needs one
    /// line to type into, and a batch of zero recipients is not a send.
    pub fn del_send_row(&mut self) {
        if self.s_rows.len() <= 1 {
            self.s_rows[0] = SendRow::default();
            self.s_row = 0;
            return;
        }
        self.s_rows.remove(self.s_row);
        self.s_row = self.s_row.min(self.s_rows.len() - 1);
    }

    /// The send source parsed from the form's from field.
    pub fn send_source(&self) -> Result<wallet::SendSource, String> {
        wallet::SendSource::parse(&self.s_from)
    }

    /// Selectable `from` sources on the Send form: aggregate (`all`), `main`,
    /// every known subaddress on account 0, and any other account/minor that
    /// holds funds or carries a label.
    pub(super) fn send_source_choices(
        &self,
    ) -> Vec<(wallet::SendSource, String, Option<String>, u64, u64)> {
        let v = &self.view;
        let mut addrs: Vec<(u32, u32)> = vec![(0, 0)];
        for m in 1..=v.known {
            addrs.push((0, m));
        }
        for h in &v.holdings {
            if let Some((a, m)) = h.subaddress {
                addrs.push((a, m));
            }
        }
        for o in &v.outputs {
            if let Some((a, m)) = o.subaddress {
                addrs.push((a, m));
            }
        }
        for &(a, m) in v.labels.keys() {
            addrs.push((a, m));
        }
        addrs.sort_unstable();
        addrs.dedup();

        let mut choices = Vec::with_capacity(addrs.len() + 1);
        choices.push((
            wallet::SendSource::Aggregate,
            String::new(),
            None,
            v.unlocked,
            v.balance,
        ));
        for (a, m) in addrs {
            let source = wallet::SendSource::Address(a, m);
            let spec = if a == 0 && m == 0 {
                "main".to_string()
            } else if a == 0 {
                m.to_string()
            } else {
                format!("{a}/{m}")
            };
            let name = v.labels.get(&(a, m)).cloned();
            let spendable = self.source_available(v, source);
            let holding = v
                .holdings
                .iter()
                .find(|h| source.matches_tag(h.subaddress))
                .map(|h| h.amount)
                .unwrap_or(spendable);
            choices.push((source, spec, name, spendable, holding));
        }
        choices
    }

    /// Walk the send form's `from` subaddress list with ↑/↓ or wheel.
    pub fn step_send_source(&mut self, delta: i32) {
        let choices = self.send_source_choices();
        if choices.is_empty() {
            return;
        }
        let cur = self
            .send_source()
            .ok()
            .and_then(|s| choices.iter().position(|(c, _, _, _, _)| *c == s))
            .unwrap_or(0);
        let next = clamp(cur as i32 + delta, choices.len());
        self.s_from = choices[next].1.clone();
        self.send_confirm = None;
        zeroize::Zeroize::zeroize(&mut *self.s_password);
        self.send_prebuilt = None;
    }

    /// Select one `from` choice by index (e.g. from a click on the inline list).
    pub fn select_send_source(&mut self, idx: usize) {
        let choices = self.send_source_choices();
        if let Some((_, spec, _, _, _)) = choices.get(idx) {
            self.focus = Some(Focus::SFrom);
            self.s_from = spec.clone();
            self.send_confirm = None;
            zeroize::Zeroize::zeroize(&mut *self.s_password);
            self.send_prebuilt = None;
        }
    }

    /// Unlocked balance the chosen source can spend. Aggregate uses the
    /// wallet total; an address sums only that address's unlocked coins.
    pub(super) fn source_available(&self, v: &WalletView, source: wallet::SendSource) -> u64 {
        if source == wallet::SendSource::Aggregate {
            return v.unlocked;
        }
        v.outputs
            .iter()
            .filter(|o| {
                source.matches_tag(o.subaddress)
                    && !o.frozen
                    && o.height + wallet::UNLOCK_WINDOW <= v.tip
            })
            .map(|o| o.amount)
            .sum()
    }

    /// Rows that carry a payment. A blank row at the end is where the
    /// next payee would be typed, so opening the batch form and filling
    /// one row is still a one-payee send; a blank row *between* two
    /// filled ones is not skipped.
    pub(super) fn send_rows_filled(&self) -> usize {
        let mut n = self.s_rows.len();
        while n > 1
            && self.s_rows[n - 1].addr.trim().is_empty()
            && self.s_rows[n - 1].amount.trim().is_empty()
        {
            n -= 1;
        }
        n
    }

    /// The recipients exactly as typed, in order. This is what the
    /// review quotes, and what a later edit is compared against.
    pub fn send_request(&self) -> Vec<(String, String)> {
        if self.sweeping {
            // The amount is the wallet's, so the row carries none: what
            // the review is compared against is the destination.
            vec![(self.s_addr.trim().to_string(), String::new())]
        } else if self.s_multi {
            self.s_rows[..self.send_rows_filled()]
                .iter()
                .map(|r| (r.addr.trim().to_string(), r.amount.trim().to_string()))
                .collect()
        } else {
            vec![(
                self.s_addr.trim().to_string(),
                self.s_amount.trim().to_string(),
            )]
        }
    }

    /// `esc`: close help, else drop back to the balance pane. Returns false
    /// when there was no inner layer left to unwind. Also the way out of the
    /// node picker on the unlock screen.
    pub fn close(&mut self) -> bool {
        // Dismiss active modals, cards, and pickers in the same top-down
        // precedence order as `handle_key` and `draw`.
        if self.node_opts.is_some() {
            self.close_node_opts();
            return true;
        }
        if self.add_node.is_some() {
            self.cancel_add_node();
            return true;
        }
        // The password card is modal: esc drops what was typed and nothing else.
        if self.pw_change.is_some() {
            self.cancel_password_change();
            return true;
        }
        if self.delete_account_card.is_some() {
            self.cancel_delete_account_card();
            return true;
        }
        if self.wallet_file_card.is_some() {
            self.cancel_wallet_file_card();
            return true;
        }
        // The seed card hides on esc even after the words are up, so the
        // second esc is not what puts them away.
        if self.seed_card.is_some() {
            self.cancel_seed_card();
            return true;
        }
        if self.donate_card.is_some() {
            self.cancel_donate_card();
            return true;
        }
        if self.request_card.is_some() {
            self.cancel_request_card();
            return true;
        }
        if self.contact_add.is_some() {
            self.cancel_contact_add();
            return true;
        }
        if self.contact_picker.is_some() {
            self.cancel_contact_picker();
            return true;
        }
        if self.asset_picker.is_some() {
            self.cancel_asset_picker();
            return true;
        }
        if self.payout_picker.is_some() {
            self.cancel_payout_picker();
            return true;
        }
        if self.fiat_picker.is_some() {
            self.cancel_fiat_picker();
            return true;
        }
        if self.keys_card.is_some() || self.keys_auth.is_some() {
            self.cancel_keys_card();
            return true;
        }
        if self.account_picker.is_some() {
            self.cancel_account_picker();
            return true;
        }
        if self.lang_picker.is_some() {
            self.cancel_lang_picker();
            return true;
        }
        if self.theme_picker.is_some() {
            self.cancel_theme_picker();
            return true;
        }
        if self.fee_picker.is_some() {
            self.cancel_fee_picker();
            return true;
        }
        if self.network_picker.is_some() {
            self.cancel_network_picker();
            return true;
        }
        if self.show_help {
            self.show_help = false;
            return true;
        }
        // Back out one layer at a time: a transaction detail returns to
        // the list it came from, a list narrowed by `/find` shows the
        // whole history again, and only then does esc leave the pane.
        if self.show_tx {
            self.show_tx = false;
            return true;
        }
        if self.hist_filter.is_some() {
            self.hist_filter = None;
            return true;
        }
        // On the lock screen the prompt only ever holds a command, so esc
        // puts a half-typed one down before it dismisses the form behind
        // it.
        if !self.unlocked && !self.prompt.is_empty() {
            self.prompt.clear();
            self.menu_sel = 0;
            return true;
        }
        // A batch is a form, not a pane: esc leaves the form first, so a
        // half-typed batch is not thrown away by the same key that
        // should only put the cursor down.
        if self.s_multi && self.focus.is_some() {
            self.focus = None;
            return true;
        }
        // With a trade up, esc puts the cursor down before it leaves the
        // pane: the deposit card is the subject, and Tab is how the form
        // comes back.
        if self.pane == Pane::Swap && self.swap.trade.is_some() && self.focus.is_some() {
            self.focus = None;
            return true;
        }
        // Already at the balance with nothing open over it: there is no
        // inner layer left, so the caller may back out of the wallet.
        if self.pane == Pane::Balance
            && self.lock_pane.is_none()
            && !self.form_open
            && self.focus.is_none()
            && self.prompt.is_empty()
            && !self.s_multi
        {
            return false;
        }
        self.lock_pane = None;
        self.form_open = false;
        self.show_tx = false;
        self.focus = None;
        self.send_confirm = None;
        self.send_prebuilt = None;
        zeroize::Zeroize::zeroize(&mut *self.s_password);
        self.prompt.clear();
        self.menu_sel = 0;
        self.clear_note();
        self.pane = Pane::Balance;
        true
    }

    /// The fields of whichever surface owns the keyboard. The visible
    /// surface owns Tab: an open pane's fields win even on the unlock
    /// screen, else Tab types into a hidden form.
    pub(crate) fn fields(&self) -> Vec<Focus> {
        // Once the words are up there is nothing left to type, so Tab has
        // no field to walk to.
        if self.delete_account_card.is_some() {
            return vec![Focus::DeleteAccountPassword];
        }
        if self.wallet_file_card.is_some() {
            return vec![Focus::WalletFilePassword];
        }
        if self.seed_card.is_some() {
            return if self.seed_words.is_some() {
                vec![]
            } else {
                vec![Focus::SeedPassword]
            };
        }
        if self.keys_auth.is_some() || self.keys_card.is_some() {
            return if self.keys_card.is_some() {
                vec![]
            } else {
                vec![Focus::KeysPassword]
            };
        }
        if self.pw_change.is_some() {
            return vec![Focus::PwCurrent, Focus::PwNew, Focus::PwConfirm];
        }
        if self.contact_add.is_some() {
            return vec![Focus::ContactName, Focus::ContactAddr];
        }
        if self.add_node.is_some() {
            return vec![Focus::AddNodeUrl, Focus::AddNodeUser, Focus::AddNodePass];
        }
        if let Some(p) = self.lock_pane {
            return match p {
                Pane::Node => vec![Focus::NodeUrl],
                _ => vec![],
            };
        }
        if !self.unlocked {
            if !self.form_open {
                return vec![];
            }
            let mut fields = match self.unlock_mode {
                UnlockMode::Create | UnlockMode::Open => vec![Focus::UName, Focus::UPassword],
                UnlockMode::Restore => vec![Focus::UName, Focus::UPassword, Focus::USeed],
            };
            // A seed offset only exists when the words are being made or
            // read, and only builds with the feature can compute it.
            if passphrase_supported() && self.unlock_mode != UnlockMode::Open {
                fields.push(Focus::UPassphrase);
            }
            if self.unlock_mode == UnlockMode::Restore {
                fields.push(Focus::UHeight);
            }
            // Open has no daemon field: connecting is /connect's job.
            // The picker still stashes its URL into u_daemon, so a
            // /connect before /open auto-connects on unlock.
            if self.unlock_mode != UnlockMode::Open {
                fields.push(Focus::UDaemon);
            }
            return fields;
        }
        match self.pane {
            Pane::Send => {
                if self.send_confirm.is_some() {
                    vec![Focus::SPassword]
                } else {
                    vec![Focus::SAddr, Focus::SAmount, Focus::SFrom]
                }
            }
            // The amount comes last: Enter is how a quote is fetched, so
            // the field Tab lands on at the end has to be the one that
            // submits, not the payout, whose Enter opens a list.
            Pane::Swap => vec![Focus::SwFrom, Focus::SwTo, Focus::SwPayout, Focus::SwAmount],
            Pane::Node => vec![Focus::NodeUrl],
            _ => vec![],
        }
    }

    pub fn cycle_focus(&mut self) {
        self.cycle_focus_by(1);
    }

    pub fn cycle_focus_back(&mut self) {
        self.cycle_focus_by(-1);
    }

    pub(super) fn cycle_focus_by(&mut self, dir: i32) {
        let list = self.fields();
        if list.is_empty() {
            return;
        }
        self.focus = Some(match self.focus {
            Some(f) => {
                let i = list.iter().position(|&x| x == f).unwrap_or(0) as i32;
                list[((i + dir).rem_euclid(list.len() as i32)) as usize]
            }
            // Tab enters the form where the typing actually happens:
            // restoring means pasting a seed, and the name already has a
            // usable default.
            None => {
                if !self.unlocked && self.unlock_mode == UnlockMode::Restore {
                    Focus::USeed
                } else {
                    list[0]
                }
            }
        });
    }

    pub fn type_char(&mut self, c: char) {
        if let Some(f) = self.focus {
            if let Some(b) = self.buf_mut(f) {
                b.push(c);
            }
        }
    }

    /// Whether the focused field has nothing typed yet. Used to tell a
    /// `/` that starts a command from one that is a character inside a
    /// password, subaddress spec (`0/1`), or URL: an empty field has no
    /// character to lose.
    pub fn field_empty(&self) -> bool {
        let row = self.s_row.min(self.s_rows.len().saturating_sub(1));
        match self.focus {
            None => true,
            Some(Focus::UName) => self.u_name.is_empty(),
            Some(Focus::UPassword) => self.u_password.is_empty(),
            Some(Focus::UPassphrase) => self.u_passphrase.is_empty(),
            Some(Focus::USeed) => self.u_seed.is_empty(),
            Some(Focus::UHeight) => self.u_height.is_empty(),
            Some(Focus::UDaemon) => self.u_daemon.is_empty(),
            Some(Focus::SAddr) if self.s_multi => {
                self.s_rows.get(row).is_some_and(|r| r.addr.is_empty())
            }
            Some(Focus::SAmount) if self.s_multi => {
                self.s_rows.get(row).is_some_and(|r| r.amount.is_empty())
            }
            Some(Focus::SAddr) => self.s_addr.is_empty(),
            Some(Focus::SAmount) => self.s_amount.is_empty(),
            Some(Focus::SFrom) => self.s_from.is_empty(),
            Some(Focus::SwFrom) => self.swap.from.is_empty(),
            Some(Focus::SwTo) => self.swap.to.is_empty(),
            Some(Focus::SwAmount) => self.swap.amount.is_empty(),
            Some(Focus::SwPayout) => self.swap.payout_addr.is_empty(),
            Some(Focus::NodeUrl) => self.node_url.is_empty(),
            Some(Focus::ContactName) => self.contact_add.as_ref().is_none_or(|c| c.name.is_empty()),
            Some(Focus::ContactAddr) => self.contact_add.as_ref().is_none_or(|c| c.addr.is_empty()),
            Some(Focus::AddNodeUrl) => self.add_node.as_ref().is_none_or(|c| c.url.is_empty()),
            Some(Focus::AddNodeUser) => self.add_node.as_ref().is_none_or(|c| c.user.is_empty()),
            Some(Focus::AddNodePass) => {
                self.add_node.as_ref().is_none_or(|c| c.password.is_empty())
            }
            Some(_) => false,
        }
    }

    /// Insert a whole paste as one edit. Whitespace runs collapse to a
    /// single space: a seed copied out of a chat window wraps, and a
    /// trailing newline would otherwise read as Enter and submit.
    pub fn insert_text(&mut self, text: &str) {
        // The backup gate owns the keyboard; a stray paste must not type
        // into a form the user cannot see. The same goes for a revealed
        // seed, whose card has no field left to type into.
        if self.pending_backup.is_some()
            || (self.seed_card.is_some() && self.focus.is_none())
            || self.keys_card.is_some()
        {
            return;
        }
        // A clipboard can hold megabytes; a field only ever needs a line.
        // One allocation: capped + whitespace-collapsed in a single pass
        // (the old code built a capped `String`, then a `Vec<&str>`, then
        // the joined result).
        let capped_len = text
            .char_indices()
            .nth(PASTE_MAX)
            .map(|(i, _)| i)
            .unwrap_or(text.len());
        let capped = &text[..capped_len];
        let mut flat = String::with_capacity(capped.len());
        for (i, word) in capped.split_whitespace().enumerate() {
            if i > 0 {
                flat.push(' ');
            }
            flat.push_str(word);
        }
        if flat.is_empty() {
            return;
        }
        match self.focus {
            Some(f) => {
                if let Some(b) = self.buf_mut(f) {
                    b.push_str(&flat);
                }
            }
            None => {
                self.prompt.push_str(&flat);
                self.menu_sel = 0;
            }
        }
    }

    pub fn backspace(&mut self) {
        if let Some(f) = self.focus {
            if let Some(b) = self.buf_mut(f) {
                b.pop();
            }
        }
    }

    pub(super) fn buf_mut(&mut self, f: Focus) -> Option<&mut String> {
        // The password card only exists while it is open; a stale focus
        // that outlived it must type nowhere rather than panic.
        match f {
            Focus::PwCurrent => return self.pw_change.as_mut().map(|p| &mut *p.current),
            Focus::PwNew => return self.pw_change.as_mut().map(|p| &mut *p.new),
            Focus::PwConfirm => return self.pw_change.as_mut().map(|p| &mut *p.confirm),
            Focus::SeedPassword => return self.seed_card.as_mut().map(|c| &mut *c.password),
            Focus::KeysPassword => return self.keys_auth.as_mut().map(|c| &mut *c.password),
            Focus::DeleteAccountPassword => {
                return self.delete_account_card.as_mut().map(|c| &mut *c.password);
            }
            Focus::WalletFilePassword => {
                return self.wallet_file_card.as_mut().map(|c| &mut *c.password);
            }
            Focus::ReqAmount => return self.request_card.as_mut().map(|r| &mut r.amount),
            Focus::DonateAmount => return self.donate_card.as_mut().map(|d| &mut d.amount),
            Focus::AddNodeUrl => return self.add_node.as_mut().map(|c| &mut c.url),
            Focus::AddNodeUser => return self.add_node.as_mut().map(|c| &mut c.user),
            Focus::AddNodePass => return self.add_node.as_mut().map(|c| &mut *c.password),
            Focus::ContactName => return self.contact_add.as_mut().map(|c| &mut c.name),
            Focus::ContactAddr => return self.contact_add.as_mut().map(|c| &mut c.addr),
            _ => {}
        }
        // In the batch form the two send fields belong to the selected
        // row, so typing, paste and backspace need no separate path.
        let row = self.s_row.min(self.s_rows.len().saturating_sub(1));
        Some(match f {
            Focus::UName => &mut self.u_name,
            Focus::UPassword => &mut *self.u_password,
            Focus::UPassphrase => &mut *self.u_passphrase,
            Focus::USeed => &mut *self.u_seed,
            Focus::UHeight => &mut self.u_height,
            Focus::UDaemon => &mut self.u_daemon,
            Focus::SAddr if self.s_multi => &mut self.s_rows[row].addr,
            Focus::SAmount if self.s_multi => &mut self.s_rows[row].amount,
            Focus::SAddr => &mut self.s_addr,
            Focus::SAmount => &mut self.s_amount,
            Focus::SFrom => &mut self.s_from,
            Focus::SPassword => &mut *self.s_password,
            Focus::SwFrom => &mut self.swap.from,
            Focus::SwTo => &mut self.swap.to,
            Focus::SwAmount => &mut self.swap.amount,
            Focus::SwPayout => &mut self.swap.payout_addr,
            Focus::NodeUrl => &mut self.node_url,
            // Handled by the early returns above; kept exhaustive so a
            // new focus cannot silently type into the wrong buffer.
            Focus::PwCurrent
            | Focus::PwNew
            | Focus::PwConfirm
            | Focus::SeedPassword
            | Focus::KeysPassword
            | Focus::DeleteAccountPassword
            | Focus::WalletFilePassword
            | Focus::ReqAmount
            | Focus::DonateAmount
            | Focus::AddNodeUrl
            | Focus::AddNodeUser
            | Focus::AddNodePass
            | Focus::ContactName
            | Focus::ContactAddr => return None,
        })
    }
}
