use super::*;

impl App {
    /// The picker's rows in the order it shows them: the dollar first,
    /// because it is what the quote defaults to and Enter must be able to
    /// mean "the usual one"; then whatever was pinned with `p`, in the
    /// order it was pinned; then the rest of the table. `s` swaps that for
    /// code A–Z, which is the order someone hunting for a code already has
    /// in their head. Whatever has been typed narrows either order. One
    /// set of rows — the highlight, the click targets and the drawing all
    /// read this, so they cannot disagree.
    pub fn fiat_rows(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        let mut rows: Vec<(&'static str, &'static str, &'static str)> = Vec::new();
        let mut add = |wanted: &str| {
            if let Some(row) = price::all().find(|(code, _, _)| *code == wanted) {
                if !rows.iter().any(|(code, _, _)| code == &row.0) {
                    rows.push(row);
                }
            }
        };
        add("usd");
        for code in &self.fiat_favorites {
            add(code);
        }
        for (code, _, _) in price::all() {
            add(code);
        }
        let Some(picker) = &self.fiat_picker else {
            return rows;
        };
        if picker.alpha {
            rows.sort_by_key(|(code, _, _)| *code);
        }
        let query = picker.query.trim().to_lowercase();
        if !query.is_empty() {
            rows.retain(|(code, prefix, name)| Self::fiat_row_matches(code, prefix, name, &query));
        }
        rows
    }

    /// Code, name and prefix, case-insensitively: `cad` and `canadian`
    /// should both land on the same row, and someone who remembers the
    /// sign but not the code can type `CA$`.
    pub(super) fn fiat_row_matches(code: &str, prefix: &str, name: &str, query: &str) -> bool {
        code.contains(query)
            || name.to_lowercase().contains(query)
            || prefix.to_lowercase().contains(query)
    }

    pub(super) fn fiat_query_matches(query: &str) -> bool {
        price::all().any(|(code, prefix, name)| Self::fiat_row_matches(code, prefix, name, query))
    }

    /// True when `c` cannot be another letter of the search but there is
    /// a row to act on. Typing `canadian` and pressing `p` should pin
    /// CAD, not make `canadianp`, which matches nothing; `swiss` and `s`
    /// sort for the same reason. A key the search can still grow with
    /// stays a letter, so `php`, `pkr` and `gbp` are typeable exactly as
    /// before.
    pub fn fiat_command_letter(&self, c: char) -> bool {
        let Some(picker) = &self.fiat_picker else {
            return false;
        };
        let query = picker.query.trim().to_lowercase();
        // With nothing typed there is no search to protect, and with no
        // match there is no row to pin: both stay a plain keystroke.
        if query.is_empty() || !Self::fiat_query_matches(&query) {
            return false;
        }
        let mut widened = query;
        widened.push(c.to_ascii_lowercase());
        !Self::fiat_query_matches(&widened)
    }

    /// `/fiat` on its own: the list, opened on the top row — the dollar —
    /// with the currency already in use marked by a dot instead of
    /// scrolled to. The popular rows are what most visits are for, and a
    /// list that opens halfway down hides them.
    pub fn open_fiat_picker(&mut self, current: Option<&str>) {
        let current = current.and_then(price::currency);
        self.fiat_picker = Some(FiatPicker {
            sel: 0,
            current,
            query: String::new(),
            alpha: false,
        });
        // The list owns the keyboard now; leaving `/fiat` in the prompt
        // would make the next Enter run the command again.
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    /// Walk the list. Nothing is fetched here: a poll per keystroke is how
    /// a rate-limited API starts refusing every request.
    pub fn fiat_picker_move(&mut self, delta: i32) {
        let Some(mut picker) = self.fiat_picker.take() else {
            return;
        };
        let n = self.fiat_rows().len().max(1) as i32;
        picker.sel = (picker.sel as i32 + delta).rem_euclid(n) as usize;
        self.fiat_picker = Some(picker);
    }

    pub fn fiat_picker_goto(&mut self, i: usize) {
        let Some(mut picker) = self.fiat_picker.take() else {
            return;
        };
        picker.sel = i.min(self.fiat_rows().len().saturating_sub(1));
        self.fiat_picker = Some(picker);
    }

    /// A printable key narrows the list. The highlight goes back to the
    /// top because the old index pointed into a list that no longer
    /// exists — the first match is what typing is aiming at.
    pub fn fiat_picker_type(&mut self, c: char) {
        let Some(picker) = self.fiat_picker.as_mut() else {
            return;
        };
        picker.query.push(c);
        picker.sel = 0;
    }

    /// Backspace erases one character of the filter, and keeps the
    /// highlight on the first row the wider list offers.
    pub fn fiat_picker_backspace(&mut self) {
        let Some(picker) = self.fiat_picker.as_mut() else {
            return;
        };
        picker.query.pop();
        picker.sel = 0;
    }

    /// `esc`: the first press clears what was typed, the second closes the
    /// list. True when a filter was cleared, so the caller can leave the
    /// list open.
    pub fn fiat_picker_escape(&mut self) -> bool {
        let Some(picker) = self.fiat_picker.as_mut() else {
            return false;
        };
        if picker.query.is_empty() {
            return false;
        }
        picker.query.clear();
        picker.sel = 0;
        true
    }

    /// `s`: the ordered list (dollar, pins, table) or code A–Z. The
    /// highlight stays on the currency it was on, because a sort is not a
    /// selection. Returns the new mode: true for A–Z.
    pub fn toggle_fiat_sort(&mut self) -> Option<bool> {
        let code = {
            let picker = self.fiat_picker.as_ref()?;
            self.fiat_rows().get(picker.sel).map(|(code, _, _)| *code)
        };
        let alpha = {
            let picker = self.fiat_picker.as_mut()?;
            picker.alpha = !picker.alpha;
            picker.alpha
        };
        if let Some(code) = code {
            let at = self
                .fiat_rows()
                .iter()
                .position(|(c, _, _)| *c == code)
                .unwrap_or(0);
            if let Some(picker) = self.fiat_picker.as_mut() {
                picker.sel = at;
            }
        }
        Some(alpha)
    }

    /// Whether the list is sorted A–Z, for the hint row to say.
    pub fn fiat_alpha(&self) -> bool {
        self.fiat_picker.as_ref().is_some_and(|p| p.alpha)
    }

    /// What has been typed so far, for the filter row to show.
    pub fn fiat_query(&self) -> &str {
        self.fiat_picker
            .as_ref()
            .map(|p| p.query.as_str())
            .unwrap_or("")
    }

    /// `p`: pin the highlighted currency under the dollar, or drop it from
    /// there again. Returns the code and whether it is pinned now, so the
    /// caller can say which happened — and the row moves, so the highlight
    /// follows it rather than staying on whatever took its place.
    pub fn toggle_fiat_favorite(&mut self) -> Option<(&'static str, bool)> {
        let picker = self.fiat_picker.as_ref()?;
        let code = self.fiat_rows().get(picker.sel)?.0;
        let pinned = match self.fiat_favorites.iter().position(|c| *c == code) {
            Some(i) => {
                self.fiat_favorites.remove(i);
                false
            }
            None => {
                self.fiat_favorites.push(code);
                true
            }
        };
        let at = self
            .fiat_rows()
            .iter()
            .position(|(c, _, _)| *c == code)
            .unwrap_or(0);
        if let Some(picker) = self.fiat_picker.as_mut() {
            picker.sel = at;
        }
        Some((code, pinned))
    }

    /// `esc`: nothing was chosen, so nothing changes. The quote in use
    /// keeps running.
    pub fn cancel_fiat_picker(&mut self) {
        self.fiat_picker = None;
    }

    /// Close the list and return the code to quote. The rows are read
    /// before the picker is dropped: they are filtered by what was typed,
    /// and an empty picker would hand back the unfiltered list.
    pub fn take_fiat_picker(&mut self) -> Option<&'static str> {
        let picker = self.fiat_picker.as_ref()?;
        let code = self.fiat_rows().get(picker.sel).map(|(code, _, _)| *code);
        self.fiat_picker = None;
        code
    }

    /// Open the address book, re-reading the file first. The list is per
    /// network: an address that pays on mainnet is not an address to
    /// paste into a stagenet form.
    pub fn open_contact_picker(&mut self) {
        self.reload_contacts();
        self.contact_picker = Some(ContactPicker { sel: 0 });
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    /// `a` in the address book: start a new contact. The list stays open
    /// behind the form, so esc returns to it instead of closing both.
    pub fn open_contact_add(&mut self) {
        self.contact_add = Some(ContactForm::default());
        self.focus = Some(Focus::ContactName);
    }

    pub fn cancel_contact_add(&mut self) {
        self.contact_add = None;
        self.focus = None;
    }

    /// Re-read this network's contacts from disk.
    pub fn reload_contacts(&mut self) {
        self.contacts = contacts::load(nodes::network_of(self.network_idx));
        if let Some(picker) = self.contact_picker.as_mut() {
            picker.sel = picker.sel.min(self.contacts.len().saturating_sub(1));
        }
    }

    pub fn contact_picker_move(&mut self, delta: i32) {
        let Some(mut picker) = self.contact_picker.take() else {
            return;
        };
        let n = self.contacts.len().max(1) as i32;
        picker.sel = (picker.sel as i32 + delta).rem_euclid(n) as usize;
        self.contact_picker = Some(picker);
    }

    pub fn cancel_contact_picker(&mut self) {
        self.contact_picker = None;
    }

    /// Close the list and return the highlighted contact. `None` on an
    /// empty list, so Enter there does nothing instead of copying a
    /// stale row that is no longer on screen.
    pub fn take_contact_picker(&mut self) -> Option<contacts::Contact> {
        let picker = self.contact_picker.as_ref()?;
        let contact = self.contacts.get(picker.sel).cloned();
        self.contact_picker = None;
        contact
    }

    /// The asset rows on screen: the catalogue narrowed by the search.
    /// A ticker matches, its name matches, and so does the chain — typing
    /// `tron` is how someone who thinks in networks finds Tether.
    pub fn asset_rows(&self) -> Vec<swap::Asset> {
        let Some(picker) = &self.asset_picker else {
            return Vec::new();
        };
        self.swap_assets
            .iter()
            .filter(|a| a.matches(&picker.query))
            .cloned()
            .collect()
    }

    /// Open the asset list for one side, highlighting what that side
    /// already holds so Enter on a field is a look at the choice rather
    /// than a reset of it.
    pub fn open_asset_picker(&mut self, side: SwapSide) {
        let (ticker, net) = match side {
            SwapSide::Sell => (
                self.swap.from.clone(),
                self.swap.net_of(true, &self.swap_assets),
            ),
            SwapSide::Buy => (
                self.swap.to.clone(),
                self.swap.net_of(false, &self.swap_assets),
            ),
        };
        let at = self
            .swap_assets
            .iter()
            .position(|a| a.ticker.eq_ignore_ascii_case(ticker.trim()) && a.network == net);
        self.asset_picker = Some(AssetPicker {
            side,
            sel: at.unwrap_or(0),
            query: String::new(),
        });
        // The list owns the keyboard; leaving `/swap` in the prompt would
        // make the next Enter run the command again.
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    /// `↑↓` on a sell or buy field: the next chain this ticker is offered
    /// on. A ticker on one chain has nothing to walk, so the keys do
    /// nothing there rather than pretending a choice exists.
    pub fn step_net(&mut self, from_side: bool, delta: i32) {
        let ticker = if from_side {
            self.swap.from.trim().to_lowercase()
        } else {
            self.swap.to.trim().to_lowercase()
        };
        let nets: Vec<String> = self
            .swap_assets
            .iter()
            .filter(|a| a.ticker == ticker)
            .map(|a| a.network.clone())
            .collect();
        if nets.len() < 2 {
            return;
        }
        let now = self.swap.net_of(from_side, &self.swap_assets);
        let at = nets.iter().position(|n| *n == now).unwrap_or(0) as i32;
        let next = nets[((at + delta).rem_euclid(nets.len() as i32)) as usize].clone();
        if from_side {
            self.swap.from_net = next;
        } else {
            self.swap.to_net = next;
        }
        // The quote priced the old chain, so it is not this pair's quote.
        self.swap.rate = None;
        self.swap.trade = None;
        self.swap.message.clear();
    }

    pub fn asset_picker_move(&mut self, delta: i32) {
        if self.asset_picker.is_none() {
            return;
        }
        // Counted while the picker is still open: the rows are filtered
        // by the query it holds, so a closed picker has no rows to walk.
        let n = self.asset_rows().len().max(1) as i32;
        if let Some(picker) = self.asset_picker.as_mut() {
            picker.sel = (picker.sel as i32 + delta).rem_euclid(n) as usize;
        }
    }

    pub fn asset_picker_goto(&mut self, i: usize) {
        if self.asset_picker.is_none() {
            return;
        }
        let last = self.asset_rows().len().saturating_sub(1);
        if let Some(picker) = self.asset_picker.as_mut() {
            picker.sel = i.min(last);
        }
    }

    /// A letter narrows the list and sends the highlight back to the top:
    /// the old index pointed into rows that are no longer there.
    pub fn asset_picker_type(&mut self, c: char) {
        let Some(picker) = self.asset_picker.as_mut() else {
            return;
        };
        picker.query.push(c);
        picker.sel = 0;
    }

    pub fn asset_picker_backspace(&mut self) {
        let Some(picker) = self.asset_picker.as_mut() else {
            return;
        };
        picker.query.pop();
        picker.sel = 0;
    }

    /// `esc`: the first press clears the search, the second closes.
    pub fn asset_picker_escape(&mut self) -> bool {
        let Some(picker) = self.asset_picker.as_mut() else {
            return false;
        };
        if picker.query.is_empty() {
            return false;
        }
        picker.query.clear();
        picker.sel = 0;
        true
    }

    pub fn cancel_asset_picker(&mut self) {
        self.asset_picker = None;
    }

    /// Close the list and take the highlighted asset into its side. The
    /// ticker and the chain are set together, so a field can never name a
    /// ticker on a chain that ticker is not offered on. A quote made for
    /// the old pair is dropped: it priced a different swap.
    pub fn take_asset_picker(&mut self) -> Option<(SwapSide, swap::Asset)> {
        let picker = self.asset_picker.as_ref()?;
        let (side, asset) = (
            picker.side,
            // Only the taken row is cloned; the old code cloned the
            // whole filtered list to reach one element.
            self.swap_assets
                .iter()
                .filter(|a| a.matches(&picker.query))
                .nth(picker.sel)
                .cloned()?,
        );
        self.asset_picker = None;
        match side {
            SwapSide::Sell => {
                self.swap.from = asset.ticker.clone();
                self.swap.from_net = asset.network.clone();
            }
            SwapSide::Buy => {
                self.swap.to = asset.ticker.clone();
                self.swap.to_net = asset.network.clone();
                // A payout address is coin-specific, so it cannot survive
                // a change of what is being bought. The receive pane's
                // own XMR address needs no clearing: it is picked again
                // when the buy side is xmr.
            }
        }
        self.swap.rate = None;
        self.swap.trade = None;
        self.swap.message.clear();
        Some((side, asset))
    }

    /// The receive-to rows: main first, then every address handed out,
    /// then the row that hands out the next one.
    pub fn payout_rows(&self) -> Vec<(String, PayoutChoice)> {
        let mut rows = vec![("main address".to_string(), PayoutChoice::Address(None))];
        for minor in 1..=self.view.known {
            let label = self
                .view
                .labels
                .get(&(0, minor))
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("subaddress 0/{minor}"));
            rows.push((
                format!("{label} · 0/{minor}"),
                PayoutChoice::Address(Some(minor)),
            ));
        }
        rows.push(("+ new subaddress".to_string(), PayoutChoice::New));
        rows
    }

    /// Open the receive-to list on the address the form is paying now.
    pub fn open_payout_picker(&mut self) {
        let sel = self.payout_rows().iter().position(|(_, c)| {
            *c == PayoutChoice::Address((self.receive_shown() > 0).then(|| self.receive_shown()))
        });
        self.payout_picker = Some(PayoutPicker {
            sel: sel.unwrap_or(0),
        });
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    pub fn payout_picker_move(&mut self, delta: i32) {
        let Some(mut picker) = self.payout_picker.take() else {
            return;
        };
        let n = self.payout_rows().len().max(1) as i32;
        picker.sel = (picker.sel as i32 + delta).rem_euclid(n) as usize;
        self.payout_picker = Some(picker);
    }

    pub fn payout_picker_goto(&mut self, i: usize) {
        if self.payout_picker.is_none() {
            return;
        }
        let last = self.payout_rows().len().saturating_sub(1);
        if let Some(picker) = self.payout_picker.as_mut() {
            picker.sel = i.min(last);
        }
    }

    pub fn cancel_payout_picker(&mut self) {
        self.payout_picker = None;
    }

    /// Close the list and take the highlighted choice. `None` on an empty
    /// list; the new-subaddress row is never empty, so Enter there always
    /// means the same thing.
    pub fn take_payout_picker(&mut self) -> Option<PayoutChoice> {
        let picker = self.payout_picker.as_ref()?;
        let choice = self.payout_rows().get(picker.sel).map(|(_, c)| *c)?;
        self.payout_picker = None;
        Some(choice)
    }

    // -- rendering -------------------------------------------------------
}
