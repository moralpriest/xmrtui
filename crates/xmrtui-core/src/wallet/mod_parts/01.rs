
impl OpenWallet {
    /// Anchor a new or restored wallet at `height`, clearing any pending
    /// start-at-tip flag, restore hint, or two-phase fast-scan state so the
    /// scan invariant stays consistent across all callers.
    pub fn apply_start_height(&mut self, height: u64) {
        self.restore_height = height;
        self.scanned = height;
        self.fast = None;
        self.start_at_tip = false;
        self.start_hint.clear();
    }

    pub fn new(keys: Keys, network: Network, restore_height: u64) -> Self {
        let scanner = Scanner::new(keys.view_pair());
        Self {
            keys,
            network,
            restore_height,
            scanned: restore_height,
            fast: None,
            start_hint: String::new(),
            start_at_tip: false,
            subaddress_lookahead: SUBADDRESS_LOOKAHEAD,
            subaddress_accounts: SUBADDRESS_ACCOUNTS,
            active_account: 0,
            subaddress_cursor: 1,
            epoch: 0,
            registered: (0, 0),
            scanner,
            outputs: vec![],
            seen_keys: HashSet::new(),
            key_images: HashMap::new(),
            history: vec![],
            labels: HashMap::new(),
            frozen: HashSet::new(),
            output_labels: HashMap::new(),
            tx_keys: HashMap::new(),
            deleted_accounts: HashSet::new(),
            swap_history: Vec::new(),
            file: PathBuf::new(),
            password: Zeroizing::new(String::new()),
            lock: None,
            cached_kdf: std::sync::Mutex::new(None),
        }
    }

    /// A wallet generated on this machine. Nobody can have paid it before
    /// it existed, so every block up to and including `tip` is certain to
    /// be empty for it: the scan starts at `tip + 1` instead of replaying
    /// the chain. `tip == 0` means no daemon has answered yet, which is a
    /// fact about the connection rather than the wallet — it is kept in
    /// the file so the first connect fills the height in rather than
    /// letting the scan default to genesis.
    pub fn new_at_tip(keys: Keys, network: Network, tip: u64) -> Self {
        let mut w = Self::new(keys, network, tip.saturating_add(1));
        if tip == 0 {
            // No tip yet: leave the cursor at zero, but say why, so the
            // first connect replaces it before a single block is fetched.
            w.restore_height = 0;
            w.scanned = 0;
            w.start_at_tip = true;
        }
        w
    }

    pub fn address(&self) -> String {
        self.keys.main_address(self.network)
    }

    /// Base address for `account` (account 0 is the primary address; account N > 0
    /// is subaddress `(N, 0)`).
    pub fn account_address(&self, account: u32) -> String {
        if account == 0 {
            self.address()
        } else {
            self.address_for(Some((account, 0)))
                .unwrap_or_else(|| self.address())
        }
    }

    /// Optional user label for `account`, stored under `(account, 0)` in `labels`.
    pub fn account_label(&self, account: u32) -> Option<&str> {
        self.labels.get(&(account, 0)).map(String::as_str)
    }

    /// Set or clear the label for `account`.
    pub fn set_account_label(&mut self, account: u32, label: &str) {
        let trimmed = label.trim();
        if trimmed.is_empty() {
            self.labels.remove(&(account, 0));
        } else {
            self.labels.insert((account, 0), trimmed.to_string());
        }
    }

    /// Highest account index currently known (active, labeled, or seen on chain).
    pub fn max_account(&self) -> u32 {
        let labeled = self.labels.keys().map(|(a, _)| *a).max().unwrap_or(0);
        let used = self
            .outputs
            .iter()
            .filter_map(|o| o.output.subaddress().map(|s| s.account()))
            .max()
            .unwrap_or(0);
        self.active_account.max(labeled).max(used)
    }

    /// Switch to `account`, widening scanner coverage if needed.
    pub fn switch_account(&mut self, account: u32) {
        self.deleted_accounts.remove(&account);
        self.active_account = account;
        if let Some(next_account) = account
            .checked_add(1)
            .filter(|n| *n > self.subaddress_accounts)
        {
            self.subaddress_accounts = next_account;
            if register_subaddresses(
                &mut self.scanner,
                self.registered,
                self.subaddress_accounts,
                self.subaddress_lookahead,
            ) {
                self.registered = (self.subaddress_accounts, self.subaddress_lookahead);
            }
        }
    }

    /// Visible account indices in ascending order (always includes `#0`).
    pub fn accounts(&self) -> Vec<u32> {
        (0..=self.max_account())
            .filter(|a| *a == 0 || !self.deleted_accounts.contains(a))
            .collect()
    }

    /// Delete (hide and clear labels for) `account`.
    ///
    /// Primary account `#0` and accounts with an unspent balance cannot be
    /// deleted. If `account` is currently active, switches back to `#0`.
    pub fn delete_account(&mut self, account: u32) -> Result<(), String> {
        if account == 0 {
            return Err("cannot delete primary account #0".to_string());
        }
        if self.account_balance(account) > 0 {
            return Err(format!(
                "account #{account} still has a balance — sweep or move funds first"
            ));
        }
        self.labels.retain(|&(a, _), _| a != account);
        self.deleted_accounts.insert(account);
        if self.active_account == account {
            self.active_account = 0;
        }
        Ok(())
    }

    /// Create a new account at `max_account() + 1`, optionally label it, and
    /// switch `active_account` to it.
    pub fn create_account(&mut self, label: Option<&str>) -> u32 {
        let next = self.max_account().saturating_add(1);
        self.switch_account(next);
        if let Some(l) = label {
            self.set_account_label(next, l);
        }
        next
    }

    /// Unspent balance belonging to `account` (piconero).
    pub fn account_balance(&self, account: u32) -> u64 {
        self.outputs
            .iter()
            .filter(|o| {
                !o.spent && o.output.subaddress().map(|s| s.account()).unwrap_or(0) == account
            })
            .map(|o| o.amount)
            .fold(0u64, u64::saturating_add)
    }

    /// Unlocked unspent balance belonging to `account` at `tip` (piconero).
    pub fn account_unlocked(&self, account: u32, tip: u64) -> u64 {
        self.outputs
            .iter()
            .filter(|o| {
                !o.spent
                    && o.output.subaddress().map(|s| s.account()).unwrap_or(0) == account
                    && tip.saturating_sub(o.seen_height) >= 10
            })
            .map(|o| o.amount)
            .fold(0u64, u64::saturating_add)
    }

    /// The address a `(account, minor)` index names, or `None` when it is
    /// not a subaddress this wallet can derive. The history screen shows
    /// the string because `1/12` is not something anyone can paste into
    /// an exchange.
    pub fn address_for(&self, subaddress: Option<(u32, u32)>) -> Option<String> {
        match subaddress {
            None => Some(self.address()),
            Some((account, minor)) => SubaddressIndex::new(account, minor).map(|index| {
                self.keys
                    .view_pair()
                    .subaddress(self.network, index)
                    .to_string()
            }),
        }
    }

    /// How many subaddresses have been handed out. Zero is a wallet that
    /// still only has its main address to offer.
    pub fn issued_subaddresses(&self) -> u32 {
        self.subaddress_cursor.saturating_sub(1)
    }

    /// The `(account, minor)` of the most recently handed-out subaddress,
    /// or None when there is none.
    pub fn last_subaddress(&self) -> Option<(u32, u32)> {
        (self.issued_subaddresses() > 0).then(|| (0, self.issued_subaddresses()))
    }

    /// The highest account-0 index the chain already shows. History keeps
    /// the tag of every receipt, so this covers addresses this app never
    /// issued — ones a CLI wallet handed out, and ones paid before the
    /// receive pane existed.
    fn highest_used_subaddress(&self) -> u32 {
        self.history
            .iter()
            .filter_map(|h| h.subaddress)
            .filter(|(account, _)| *account == 0)
            .map(|(_, minor)| minor)
            .max()
            .unwrap_or(0)
    }

    /// Every subaddress the receive pane can show: the ones handed out,
    /// and the ones already in use on chain. Existing addresses are
    /// reachable so one can be handed to someone again instead of a new
    /// one being minted beside it.
    pub fn known_subaddresses(&self) -> u32 {
        self.issued_subaddresses()
            .max(self.highest_used_subaddress())
    }

    /// Refuse a send source the scan does not cover: spending from an
    /// unscanned subaddress would silently ignore its outputs.
    pub fn validate_send_source(&self, source: SendSource) -> Result<(), String> {
        let SendSource::Address(account, minor) = source else {
            return Ok(());
        };
        if (account, minor) == (0, 0) {
            return Ok(());
        }
        if SubaddressIndex::new(account, minor).is_none() {
            return Err(format!("{} is not a spendable address", source.label()));
        }
        if account >= self.subaddress_accounts || minor > self.subaddress_lookahead {
            return Err(format!(
                "{} is outside the scanned range (accounts 0..{}, subaddresses up to {})",
                source.label(),
                self.subaddress_accounts,
                self.subaddress_lookahead
            ));
        }
        Ok(())
    }

    /// The name this wallet has for an address, if any.
    ///
    /// Looked up rather than folded into the stored index, because every
    /// screen builds its rows from `(account, minor)` alone and a label
    /// is only ever decoration on top of one.
    pub fn label_of(&self, subaddress: Option<(u32, u32)>) -> Option<&str> {
        subaddress
            .and_then(|i| self.labels.get(&i))
            .map(String::as_str)
    }

    /// Whether this output may not be spent. The set holds key images,
    /// so it survives a rescan that renumbers the output list.
    pub fn is_frozen(&self, key_image: &[u8; 32]) -> bool {
        self.frozen.contains(key_image)
    }

    /// Freeze or thaw one output. Returns whether the state changed, so a
    /// caller only rewrites the file when there is something to write.
    pub fn set_frozen(&mut self, key_image: [u8; 32], frozen: bool) -> bool {
        if frozen {
            self.frozen.insert(key_image)
        } else {
            self.frozen.remove(&key_image)
        }
    }

    /// The tx key for a transaction this wallet built, hex, for the detail
    /// screen and the proof line. `None` for incoming payments: only the
    /// sender knows the key.
    pub fn tx_key_hex(&self, tx_hash: &[u8; 32]) -> Option<String> {
        self.tx_keys.get(tx_hash).map(hex::encode)
    }

    /// The name this wallet has for one coin, if any.
    pub fn output_label(&self, key_image: &[u8; 32]) -> Option<&str> {
        self.output_labels.get(key_image).map(String::as_str)
    }

    /// Name one coin, or clear its name with an empty string. The same
    /// rules as a subaddress name: the text is painted into a table row,
    /// so it is trimmed, must fit, and may not contain control characters.
    pub fn set_output_label(&mut self, key_image: [u8; 32], name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            self.output_labels.remove(&key_image);
            return Ok(());
        }
        if name.chars().any(char::is_control) {
            return Err("a name cannot contain control characters".to_string());
        }
        if name.chars().count() > LABEL_MAX {
            return Err(format!("a name is at most {LABEL_MAX} characters"));
        }
        self.output_labels.insert(key_image, name.to_string());
        Ok(())
    }

    /// What the frozen outputs are worth in total, unspent only.
    pub fn frozen_balance(&self) -> u64 {
        self.outputs
            .iter()
            .filter(|o| !o.spent && self.is_frozen(&o.key_image))
            .map(|o| o.amount)
            .fold(0u64, u64::saturating_add)
    }

    /// Name a subaddress, or clear its name with an empty string.
    ///
    /// Whitespace is trimmed and control characters are refused: a name
    /// is painted into a table row, and a newline or an escape sequence
    /// would either break the row or drive the terminal. The main address
    /// is refused because it already has the only name it can have.
    pub fn set_label(&mut self, subaddress: Option<(u32, u32)>, name: &str) -> Result<(), String> {
        let Some(index) = subaddress.filter(|(a, m)| (*a, *m) != (0, 0)) else {
            return Err("only subaddresses take a name".to_string());
        };
        let name = name.trim();
        if name.is_empty() {
            self.labels.remove(&index);
            return Ok(());
        }
        if name.chars().any(char::is_control) {
            return Err("a name cannot contain control characters".to_string());
        }
        if name.chars().count() > LABEL_MAX {
            return Err(format!("a name is at most {LABEL_MAX} characters"));
        }
        self.labels.insert(index, name.to_string());
        Ok(())
    }

    /// Hand out the next subaddress on account 0 and remember it.
    ///
    /// The address is derived, not stored: this only moves the cursor, so
    /// the caller can show `address_for(Some(index))` at once. Indices run
    /// in order from 1, and the cursor is saved with the wallet — which is
    /// what makes "next" mean something after a restart.
    ///
    /// A new index is normally covered by the scan already (the lookahead
    /// is 200 deep), but past the edge the range has to grow and the chain
    /// be read again: a payment to an address handed out a moment ago must
    /// not be invisible. That rewind is the one costly case, and it is the
    /// same one a used index at the edge already causes.
    pub fn new_subaddress(&mut self) -> (u32, u32) {
        // Never hand out an index the chain already shows — even one a CLI
        // wallet used before this app existed. Two payers on one address is
        // the thing a subaddress prevents.
        let used = self.highest_used_subaddress();
        let minor = self.subaddress_cursor.max(used.saturating_add(1)).max(1);
        self.subaddress_cursor = minor.saturating_add(1);
        if minor > self.subaddress_lookahead {
            self.subaddress_lookahead = minor.saturating_add(SUBADDRESS_LOOKAHEAD);
            self.epoch += 1;
            self.scanned = self.restore_height;
            self.fast = None;
        }
        (0, minor)
    }

    pub fn balance(&self) -> u64 {
        self.outputs
            .iter()
            .filter(|o| !o.spent)
            .map(|o| o.amount)
            .fold(0u64, u64::saturating_add)
    }

    pub fn unlocked_balance(&self, tip: u64) -> u64 {
        self.outputs
            .iter()
            .filter(|o| !o.spent && o.seen_height + UNLOCK_WINDOW <= tip)
            .map(|o| o.amount)
            .fold(0u64, u64::saturating_add)
    }

    /// Unspent balance per address, biggest holding first, main address
    /// always present.
    ///
    /// Addresses with nothing on them are left out: the scan covers
    /// thousands of subaddresses, and a list of those would be a page of
    /// zeros. The amounts add up to [`OpenWallet::balance`] — this is a
    /// different cut of the same outputs, not a different count.
    pub fn address_balances(&self) -> Vec<AddressBalance> {
        fold_balances(self.outputs.iter().map(|o| {
            (
                o.output.subaddress().map(|i| (i.account(), i.address())),
                o.amount,
                o.spent,
            )
        }))
    }

    /// Distinct block heights in the history that have no time yet, which
    /// is every entry of a file written before times were kept. Capped so
    /// one call is a handful of block fetches, not a thousand.
    pub fn heights_needing_time(&self, max: usize) -> Vec<u64> {
        // Height 0 is a send that is still pending, not a block: asking a
        // node for block 0 would date it with the genesis timestamp.
        let mut heights: Vec<u64> = self
            .history
            .iter()
            .filter(|h| h.time == 0 && h.height > 0)
            .map(|h| h.height)
            .collect();
        heights.sort_unstable();
        heights.dedup();
        heights.truncate(max);
        heights
    }

    /// Set the times of the entries still missing one. Returns how many
    /// changed, so a caller knows whether the file is worth rewriting.
    pub fn apply_times(&mut self, times: &[(u64, u64)]) -> usize {
        let mut changed = 0;
        for entry in self
            .history
            .iter_mut()
            .filter(|e| e.time == 0 && e.height > 0)
        {
            if let Some(&(_, time)) = times.iter().find(|(h, _)| *h == entry.height) {
                entry.time = time;
                changed += 1;
            }
        }
        changed
    }

    /// True while an unscanned gap sits below the near-tip window: the
    /// balance may be missing old outputs, and a spend of one of them
    /// cannot be seen yet — so it is a lower *and upper* bound, not a
    /// balance.
    pub fn is_partial(&self) -> bool {
        self.fast.is_some_and(|f| self.scanned < f.lo)
    }

    /// Which region the next batch would come from.
    pub fn phase(&self, tip: u64) -> ScanPhase {
        match self.fast {
            None => ScanPhase::Plain,
            Some(f) if f.done <= tip => ScanPhase::Recent,
            Some(_) => ScanPhase::Backfill,
        }
    }

    /// `(done, total)` blocks since `restore_height`, both regions
    /// counted: how much of the whole chain restore is finished.
    pub fn scan_progress(&self, tip: u64) -> (u64, u64) {
        let done = self.scanned.saturating_sub(self.restore_height)
            + self.fast.map_or(0, |f| f.done.saturating_sub(f.lo));
        let total = tip.saturating_add(1).saturating_sub(self.restore_height);
        (done.min(total), total)
    }

    /// `(done, total)` within the region being scanned right now. A
    /// percent of the whole chain would sit at 0% for the entire
    /// near-tip pass, which reads as a hung sync; this one moves.
    pub fn phase_progress(&self, tip: u64) -> (u64, u64) {
        let top = tip.saturating_add(1);
        match self.fast {
            Some(f) if f.done <= tip => (f.done.saturating_sub(f.lo), top.saturating_sub(f.lo)),
            Some(f) => (
                self.scanned.saturating_sub(self.restore_height),
                f.lo.saturating_sub(self.restore_height),
            ),
            None => (
                self.scanned.saturating_sub(self.restore_height),
                top.saturating_sub(self.restore_height),
            ),
        }
    }

    /// Point the scan at `height` and read forward from there again.
    ///
    /// Existing outputs and history are kept: ingest de-duplicates by
    /// output key, so a rescan costs time, not a balance. Used when a
    /// payment is known to be invisible for some other reason — a
    /// subaddress range that has since widened, a restore height that
    /// turned out too late.
    pub fn rescan_from(&mut self, height: u64) {
        self.restore_height = height;
        self.scanned = height;
        self.fast = None;
        self.start_hint.clear();
        self.start_at_tip = false;
        self.epoch += 1;
    }

    /// Register the subaddresses the coverage promises, if this process
    /// has not done it yet. Called at the top of every batch so no scan
    /// path (TUI, headless session, agent) can forget to.
    pub fn prepare_scan(&mut self) {
        let (accounts, minors) = (self.subaddress_accounts, self.subaddress_lookahead);
        if register_subaddresses(&mut self.scanner, self.registered, accounts, minors) {
            self.registered = (accounts, minors);
        }
    }

    /// Grow the coverage to keep a full lookahead past the highest
    /// subaddress the chain has used. Returns true when it grew: blocks
    /// already scanned were read with fewer keys registered, so the
    /// caller has to rewind its cursor and read them again.
    pub fn widen_subaddresses(&mut self) -> bool {
        let mut used_account = 0;
        let mut used_minor = 0;
        for o in &self.outputs {
            if let Some(i) = o.output.subaddress() {
                used_account = used_account.max(i.account());
                used_minor = used_minor.max(i.address());
            }
        }
        let Some((accounts, minors)) = widened_range(
            used_account,
            used_minor,
            self.subaddress_accounts,
            self.subaddress_lookahead,
        ) else {
            return false;
        };
        self.subaddress_accounts = accounts;
        self.subaddress_lookahead = minors;
        self.epoch += 1;
        true
    }

    /// Ingest freshly scanned outputs (burning-bug duplicates skipped).
    ///
    /// Returns what the payments are worth and how many *payments* that
    /// is: change from a spend of ours is stored as an output but is not
    /// income, and several outputs of one transaction are one payment.
    /// The count is not enough to tell someone they were paid anyway: a
    /// batch of one output can be a dust attack or a month of mining, and
    /// the amount is what the screen says.
    pub fn ingest(&mut self, found: Vec<(WalletOutput, u64)>, time: u64) -> (u64, usize) {
        // A transaction this wallet spent from already has an outgoing
        // row, so its remaining outputs are change coming back, not a
        // payment received: storing the output keeps the balance right,
        // but announcing it would read as money arriving. And a payment
        // that lands in several outputs is still one payment, so its
        // rows are summed rather than listed once per output.
        let spent: HashSet<[u8; 32]> = self
            .history
            .iter()
            .filter(|h| h.kind == EntryKind::Out)
            .map(|h| h.tx_hash)
            .collect();
        let mut rows: HashMap<([u8; 32], u64), usize> = self
            .history
            .iter()
            .enumerate()
            .filter(|(_, h)| h.kind == EntryKind::In)
            .map(|(i, h)| ((h.tx_hash, h.height), i))
            .collect();
        let mut received = 0u64;
        let mut counted = 0usize;
        for (output, height) in found {
            let key = output.key().compress().to_bytes();
            if !self.seen_keys.insert(key) {
                continue; // burning-bug duplicate: unspendable, skip
            }
            let amount = output.commitment().amount;
            let tx_hash = output.transaction();
            let subaddress = output.subaddress().map(|i| (i.account(), i.address()));
            let ki = key_image(&self.keys, &output);
            let idx = self.outputs.len();
            self.key_images.insert(ki, idx);
            self.outputs.push(StoredOutput {
                output,
                amount,
                seen_height: height,
                spent: false,
                key_image: ki,
            });
            if spent.contains(&tx_hash) {
                continue;
            }
            received += amount;
            if let Some(&i) = rows.get(&(tx_hash, height)) {
                let h = &mut self.history[i];
                h.amount = h.amount.saturating_add(amount);
                if h.subaddress != subaddress {
                    h.subaddress = None;
                }
                continue;
            }
            rows.insert((tx_hash, height), self.history.len());
            self.history.push(HistoryEntry {
                kind: EntryKind::In,
                height,
                amount,
                tx_hash,
                label: "received".to_string(),
                subaddress,
                time,
                fee: None,
                hex: None,
                note: None,
            });
            counted += 1;
        }
        (received, counted)
    }

    /// Complete a send this wallet broadcast but has not seen mined.
    ///
    /// A send is recorded at height 0 when it is published, because the
    /// tip it was built against is not the block that mines it. This is
    /// the event that makes it real: the hash is exact, so a transaction
    /// that merely spends the same inputs cannot confirm it. A send that
    /// never gets mined stays pending instead of aging into a confirmation
    /// count it never earned.
    fn confirm_pending(&mut self, hashes: &[[u8; 32]], height: u64, time: u64) -> usize {
        let mut n = 0;
        for entry in self.history.iter_mut().filter(|h| h.height == 0) {
            if hashes.contains(&entry.tx_hash) {
                entry.height = height;
                entry.time = time;
                n += 1;
            }
        }
        n
    }

    /// Mark our outputs spent by key image (detects spends incl. restores).
    ///
    /// One transaction is one row: a spend that draws on two of our
    /// outputs is not two transfers. The row carries the *spending*
    /// transaction's hash, so its date and figures are the transaction it
    /// names — the funding hash made a send look like the payment that
    /// paid for it. `change` is what that transaction returned to this
    /// wallet and `fee` what it paid the network; neither left as a
    /// payment, so neither is part of the amount. Keeping the fee for the
    /// row also makes a scanned spend agree with one recorded at
    /// broadcast: recipients in `amount`, fee in `fee`.
    pub fn mark_spent_images(
        &mut self,
        images: &[[u8; 32]],
        height: u64,
        time: u64,
        tx_hash: [u8; 32],
        change: u64,
        fee: u64,
    ) -> u64 {
        // The row exists already — normally a send recorded at broadcast
        // that has just been mined — so the scan has nothing to add. But
        // an input can also have been marked spent by a pending send that
        // was later dropped, and the transaction that really spent it
        // still deserves a row.
        if self
            .history
            .iter()
            .any(|h| h.kind == EntryKind::Out && h.tx_hash == tx_hash)
        {
            return 0;
        }
        let mut spent = 0u64;
        let mut tags = vec![];
        for img in images {
            if let Some(&idx) = self.key_images.get(img) {
                if !self.outputs[idx].spent {
                    self.outputs[idx].spent = true;
                }
                spent = spent.saturating_add(self.outputs[idx].amount);
                tags.push(self.outputs[idx].subaddress_tag());
            }
        }
        let Some(first) = tags.first().copied() else {
            return 0;
        };
        // A spend from several subaddresses has no single source, so the
        // row falls back to `main` rather than naming one of them.
        let subaddress = if tags.iter().all(|t| *t == first) {
            first
        } else {
            None
        };
        let amount = spent.saturating_sub(change).saturating_sub(fee);
        self.history.push(HistoryEntry {
            kind: EntryKind::Out,
            height,
            amount,
            tx_hash,
            label: "spent".to_string(),
            subaddress,
            time,
            fee: Some(fee),
            hex: None,
            note: None,
        });
        amount
    }

    /// Attach a note to a transaction, by hex hash. An empty (or blank)
    /// note clears it. Returns false when nothing carries that hash, so a
    /// typo reports itself instead of silently writing nowhere.
    ///
    /// The cap is counted in characters, not bytes: a note is prose, and
    /// splitting a multi-byte character to hit a byte budget would store
    /// mojibake in a file that outlives this process.
    pub fn set_note(&mut self, tx_hash_hex: &str, text: &str) -> bool {
        let Ok(bytes) = hex::decode(tx_hash_hex.trim()) else {
            return false;
        };
        let Ok(hash) = <[u8; 32]>::try_from(bytes.as_slice()) else {
            return false;
        };
        let Some(entry) = self.history.iter_mut().find(|h| h.tx_hash == hash) else {
            return false;
        };
        let text = text.trim();
        entry.note = if text.is_empty() {
            None
        } else {
            Some(text.chars().take(NOTE_MAX).collect())
        };
        true
    }
}

/// Block times dated per pass: enough to chip away at an old history
/// without turning one sync into a chain of hundreds of fetches.
pub const TIME_BACKFILL_MAX: usize = 16;

impl OpenWallet {
    /// Outgoing rows written before fees were kept carry the fee inside
    /// `amount`. Only the chain can say how much of that was the fee, so
    /// this names the transactions still to ask about, deduplicated and
    /// `max` at a time.
    pub fn outgoing_needing_fee(&self, max: usize) -> Vec<[u8; 32]> {
        let mut hashes: Vec<[u8; 32]> = self
            .history
            .iter()
            .filter(|h| h.kind == EntryKind::Out && h.fee.is_none() && h.height > 0)
            .map(|h| h.tx_hash)
            .collect();
        hashes.sort_unstable();
        hashes.dedup();
        hashes.truncate(max);
        hashes
    }

    /// Split a fee out of an old outgoing amount.
    ///
    /// Those rows recorded `inputs - change`, which is the recipients
    /// plus the fee; the corrected figure is what a send records at
    /// broadcast. Entries already carrying a fee are left alone, so this
    /// is safe to run again after an interrupted repair.
    pub fn apply_fees(&mut self, fees: &[([u8; 32], u64)]) -> usize {
        let mut changed = 0;
        for entry in self
            .history
            .iter_mut()
            .filter(|h| h.kind == EntryKind::Out && h.fee.is_none() && h.height > 0)
        {
            if let Some(&(_, fee)) = fees.iter().find(|(hash, _)| *hash == entry.tx_hash) {
                // A pre-RingCT transaction has no fee field; it also cannot
                // spend this wallet's CLSAG outputs, so leave the row as it is.
                if fee == 0 {
                    continue;
                }
                entry.amount = entry.amount.saturating_sub(fee);
                entry.fee = Some(fee);
                changed += 1;
            }
        }
        changed
    }
}

/// Outgoing rows repaired per pass, like [`TIME_BACKFILL_MAX`]: enough to
/// make progress on an old file without a sync spent entirely on fetches.
pub const FEE_BACKFILL_MAX: usize = 64;

/// Ask the daemon what each transaction paid in fees.
///
/// Pruned transactions are enough — the fee lives in the RingCT base — and
/// the hashes are the wallet's own, so this is one small batch rather than
/// a block download.
pub async fn fetch_fees(
    daemon: &Daemon,
    hashes: &[[u8; 32]],
) -> Result<Vec<([u8; 32], u64)>, String> {
    if hashes.is_empty() {
        return Ok(vec![]);
    }
    // The validated interface checks each transaction hashes to what was
    // asked for, which matters before an amount is changed on its word.
    let txs = ProvidesTransactions::pruned_transactions(daemon, hashes)
        .await
        .map_err(|e| format!("transaction fees: {e}"))?;
    let mut fees = Vec::with_capacity(txs.len());
    for (hash, tx) in hashes.iter().zip(txs) {
        let fee = match tx {
            Transaction::V2 {
                proofs: Some(proofs),
                ..
            } => proofs.base.fee,
            _ => 0,
        };
        if fee > 0 {
            fees.push((*hash, fee));
        }
    }
    Ok(fees)
}

/// Split fees out of outgoing history rows recorded before fees were kept.
///
/// One batch of `max` transactions per call, best-effort: a repair must not
/// hold up a sync that otherwise works.
pub async fn backfill_fees(
    daemon: &Daemon,
    wallet: &mut OpenWallet,
    max: usize,
) -> Result<usize, String> {
    let hashes = wallet.outgoing_needing_fee(max);
    if hashes.is_empty() {
        return Ok(0);
    }
    let fees = fetch_fees(daemon, &hashes).await?;
    Ok(wallet.apply_fees(&fees))
}
