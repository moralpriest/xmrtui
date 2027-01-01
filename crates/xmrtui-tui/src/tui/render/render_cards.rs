use super::*;

impl App {
    /// The `/request` (and `a`) card: the amount, the address it is for,
    /// and the QR all three produce, previewed live from what has been
    /// typed. A box rather than a command line, because the number and
    /// the picture are the same decision.
    pub(super) fn draw_request(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(card_state) = &self.request_card else {
            return None;
        };
        let quote = self.send_quote_for(&card_state.amount);
        let amount = Self::parse_send_amount(&card_state.amount, quote)
            .ok()
            .filter(|p| *p > 0);
        // The code the Enter key would hand out, so the preview cannot
        // disagree with the pane behind it.
        let payload = wallet::payment_uri(&self.shown_address(), amount);
        // What the card can hold inside its border. The code is fitted to
        // that first, so a 25-row window gets the trimmed code rather than
        // no code at all — and the caption is only drawn when there is a
        // spare row for it.
        let budget = area.height.saturating_sub(2);
        let rows = if self.stealth || amount.is_none() {
            None
        } else {
            qr_rows_fitted(&payload, budget)
        };
        let caption = rows.as_ref().is_some_and(|r| r.len() < budget as usize);
        let qr_cols = rows.as_ref().map(|r| qr_width(r)).unwrap_or(0);
        // Wide enough for the code, a caption, and a column that can hold
        // the whole address (95 characters in readable chunks); the same
        // height as the code, so nothing is clipped to fit.
        let w = area.width.min(qr_cols.saturating_add(51).max(60));
        let h = area.height.min(
            rows.as_ref()
                .map(|r| r.len() as u16 + if caption { 3 } else { 2 })
                .unwrap_or(0)
                .max(16),
        );
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, card_area, crate::i18n::tr("request"));
        let (text_rect, qr_rect) = if qr_cols > 0 && inner.width >= qr_cols + 24 {
            let c = Layout::horizontal([
                Constraint::Min(0),
                Constraint::Length(2),
                Constraint::Length(qr_cols),
            ])
            .split(inner);
            (c[0], Some(c[2]))
        } else {
            (inner, None)
        };
        let mut form = Form::new(text_rect);
        // The number first: it is what the card is for and what the
        // keyboard is editing. Green because it is money, the same tint
        // the pane gives a request, and only once it parses — a half-typed
        // `0.2` is not an amount yet.
        form.set_focus(self.focus);
        form.field(
            crate::i18n::tr("amount"),
            Focus::ReqAmount,
            &card_state.amount,
            false,
        );
        match amount {
            Some(p) => form.kv(
                crate::i18n::tr("asks for"),
                &format!("{} XMR", self.xmr(p)),
                theme::ok(),
            ),
            None if card_state.amount.trim().is_empty() => {
                form.dim(crate::i18n::tr("empty clears the request"))
            }
            None if price::detect_currency(&card_state.amount)
                .is_some_and(|ccy| quote.is_none_or(|p| !p.currency.eq_ignore_ascii_case(ccy))) =>
            {
                let ccy = price::detect_currency(&card_state.amount)
                    .unwrap_or("usd")
                    .to_uppercase();
                form.dim(&format!("fetching XMR/{ccy} price…"));
            }
            None => form.dim(crate::i18n::tr("not an amount yet")),
        }
        if qr_rect.is_none() && amount.is_some() {
            form.dim(crate::i18n::tr("no room for the QR in this window"));
        }
        form.hairline();
        // The address itself, not just its name: this is the string the
        // payer compares against and the code encodes. Chunked rather
        // than wrapped, like the receive pane, so the pieces line up.
        form.heading(&self.receive_label());
        let shown = self.shown_address();
        let addr = self.addr(&shown);
        if addr.is_empty() {
            form.dim(crate::i18n::tr("no address yet"));
        } else {
            let w = ((text_rect.width as usize).saturating_sub(VALUE_X as usize)).clamp(8, 40);
            for chunk in char_chunks(&addr, w) {
                form.value(&chunk, theme::text());
            }
        }
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        // Two short lines rather than one that gets clipped: the column
        // beside the code is about 40 wide, and narrower still once the
        // card has to share a small terminal with the code.
        if text_rect.width >= 36 {
            form.keys(&[
                ("enter", crate::i18n::tr("sets it")),
                ("esc", crate::i18n::tr("cancels")),
            ]);
            form.keys(&[("↑↓", crate::i18n::tr("picks the address"))]);
        } else {
            form.keys(&[
                ("enter", crate::i18n::tr("set")),
                ("esc", crate::i18n::tr("cancel")),
            ]);
            form.keys(&[("↑↓", crate::i18n::tr("address"))]);
        }
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), text_rect);
        if let Some(qa) = qr_rect {
            if let Some(rows) = rows {
                // A caption so the code reads as the thing to scan, not
                // decoration: the card has no second border to label. It
                // is the first thing to go when a short window needs the
                // row for the code itself.
                let code = if caption {
                    let parts =
                        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(qa);
                    f.render_widget(
                        Paragraph::new(Line::styled(
                            crate::i18n::tr("scan to pay"),
                            theme::accent_soft(),
                        )),
                        parts[0],
                    );
                    parts[1]
                } else {
                    qa
                };
                if rows.len() > code.height as usize {
                    let mut short = Form::new(code);
                    short.dim(crate::i18n::tr("no room for the QR"));
                    short.dim(&crate::trf!("{} rows, {} needed", code.height, rows.len()));
                    let (lines, _) = short.finish();
                    f.render_widget(Paragraph::new(lines), code);
                } else {
                    self.draw_qr(f, &rows, code);
                }
            }
        }
        cursor
    }

    /// `a` in the Nodes card: a custom host plus an optional login. The
    /// URL field is the entry; username and password may stay blank for an
    /// open node, and a password needs a username.
    pub(super) fn draw_add_node(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(card_state) = &self.add_node else {
            return None;
        };
        let w = area.width.min(72);
        let h = area
            .height
            .min(if self.note_get().is_some() { 11 } else { 9 });
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, card_area, crate::i18n::tr("add node"));
        let mut form = Form::new(inner);
        form.set_focus(self.focus);
        form.field(
            crate::i18n::tr("host / url"),
            Focus::AddNodeUrl,
            &card_state.url,
            false,
        );
        form.field(
            crate::i18n::tr("username"),
            Focus::AddNodeUser,
            &card_state.user,
            false,
        );
        form.field(
            crate::i18n::tr("password"),
            Focus::AddNodePass,
            &card_state.password,
            true,
        );
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        form.hint(crate::i18n::tr(
            "login is optional — enter connects · esc cancels",
        ));
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cursor
    }

    /// `/donate`: the project's address and the QR a phone can scan.
    /// The amount is editable (XMR or fiat), `esc` leaves it and `^c`
    /// copies the address.
    pub(super) fn draw_donate(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(card_state) = &self.donate_card else {
            return None;
        };
        let quote = self.send_quote_for(&card_state.amount);
        let amount = Self::parse_send_amount(&card_state.amount, quote)
            .ok()
            .filter(|p| *p > 0);
        // The same link Enter would pay, so a phone scanning the card and
        // a wallet sending from this screen ask for the same thing.
        let payload = wallet::payment_uri(DONATE_ADDRESS, amount);
        // A 95-character address is a ~41x21 code. A short window gets
        // the code without its quiet zone rather than none at all; one
        // that still does not fit is left out instead of clipped, because
        // half a QR looks like one and cannot be scanned.
        let budget = area.height.saturating_sub(2);
        let rows = qr_rows_fitted(&payload, budget);
        let qr_cols = rows.as_ref().map(|r| qr_width(r)).unwrap_or(0);
        let w = area.width.min(qr_cols.saturating_add(51).max(60));
        let h = area.height.min(
            rows.as_ref()
                .map(|r| r.len() as u16 + 2)
                .unwrap_or(0)
                .max(12),
        );
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, card_area, crate::i18n::tr("donate"));
        let (text_rect, qr_rect) = if qr_cols > 0 && inner.width >= qr_cols + 24 {
            let c = Layout::horizontal([
                Constraint::Min(0),
                Constraint::Length(2),
                Constraint::Length(qr_cols),
            ])
            .split(inner);
            (c[0], Some(c[2]))
        } else {
            (inner, None)
        };
        let mut form = Form::new(text_rect);
        // The amount first: it is what the keyboard edits and what Enter
        // reviews. The address under it is fixed, not a field.
        form.set_focus(self.focus);
        form.field(
            crate::i18n::tr("amount"),
            Focus::DonateAmount,
            &card_state.amount,
            false,
        );
        match amount {
            Some(p) => form.kv(
                crate::i18n::tr("tips"),
                &format!("{} XMR", wallet::format_xmr_short(p)),
                theme::ok(),
            ),
            None if card_state.amount.trim().is_empty() => {
                form.dim(crate::i18n::tr("type an amount in XMR or fiat"))
            }
            None if price::detect_currency(&card_state.amount)
                .is_some_and(|ccy| quote.is_none_or(|p| !p.currency.eq_ignore_ascii_case(ccy))) =>
            {
                let ccy = price::detect_currency(&card_state.amount)
                    .unwrap_or("usd")
                    .to_uppercase();
                form.dim(&format!("fetching XMR/{ccy} price…"));
            }
            None => form.dim(crate::i18n::tr("not an amount yet")),
        }
        form.kv(crate::i18n::tr("network"), "mainnet", theme::muted());
        form.dim(crate::i18n::tr("a tip keeps the app free"));
        form.hairline();
        form.heading(DONATE_ALIAS);
        // Chunked like the receive pane: an address is copied and
        // compared in pieces, not read as one 95-character line.
        let cw = ((text_rect.width as usize).saturating_sub(VALUE_X as usize)).clamp(8, 40);
        for chunk in char_chunks(DONATE_ADDRESS, cw) {
            form.value(&chunk, theme::text());
        }
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        form.keys(&[
            ("enter", crate::i18n::tr("review the tip")),
            ("esc", crate::i18n::tr("cancel")),
        ]);
        let copy_key = if card_state.amount.is_empty() {
            "c"
        } else {
            "^c"
        };
        form.keys(&[(copy_key, crate::i18n::tr("copy address"))]);
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), text_rect);
        if let Some((qa, rows)) = qr_rect.zip(rows.as_ref()) {
            // A caption inside the card's own border, the same way the
            // request card labels its code: a second box would cost two
            // rows out of the code on a 25-row terminal.
            let code = if rows.len() < qa.height as usize {
                let parts = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(qa);
                f.render_widget(
                    Paragraph::new(Line::styled(
                        crate::i18n::tr("scan to tip"),
                        theme::accent_soft(),
                    )),
                    parts[0],
                );
                parts[1]
            } else {
                qa
            };
            if rows.len() > code.height as usize {
                let mut short = Form::new(code);
                short.dim(crate::i18n::tr("no room for the QR here"));
                short.dim(crate::i18n::tr("^c copies the address"));
                let (lines, _) = short.finish();
                f.render_widget(Paragraph::new(lines), code);
            } else {
                self.draw_qr(f, rows, code);
            }
        }
        cursor
    }

    /// The `/password` card. Masked like the unlock form, because the
    /// point of a password is that it is not on screen.
    pub(super) fn draw_password(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(pw) = &self.pw_change else {
            return None;
        };
        let w = area.width.min(64);
        let h = area.height.min(13);
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, card_area, crate::i18n::tr("change password"));
        let mut form = Form::new(inner);
        form.set_focus(self.focus);
        form.kv(
            crate::i18n::tr("network"),
            self.network_name(),
            theme::muted(),
        );
        form.blank();
        form.field("current", Focus::PwCurrent, &pw.current, true);
        form.field("new", Focus::PwNew, &pw.new, true);
        form.field("again", Focus::PwConfirm, &pw.confirm, true);
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        form.hint(crate::i18n::tr("enter re-encrypts the file · esc cancels"));
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cursor
    }

    /// Render the 25-word mnemonic as a coloured, numbered pill grid tuned to
    /// the active theme palette: each word sits in a raised surface tile with
    /// a group-coloured index badge, crisp bold word text, and a distinct
    /// checksum accent on word 25.
    pub(super) fn push_seed_grid(form: &mut Form, words: &str, inner_width: u16, roomy: bool) {
        let ws: Vec<&str> = words.split_whitespace().collect();
        if ws.is_empty() {
            return;
        }
        let p = theme::palette();
        let avail = (inner_width as usize).saturating_sub(theme::GUTTER as usize);
        let per_row: usize = if avail >= 79 {
            5
        } else if avail >= 59 {
            4
        } else if avail >= 41 {
            3
        } else if avail >= 24 {
            2
        } else {
            1
        };
        let gaps = per_row.saturating_sub(1);
        let pill_w = ((avail.saturating_sub(gaps)) / per_row).max(8);
        let word_w = pill_w.saturating_sub(5).max(3);
        let row_accents = [p.accent, p.accent_soft, p.ok, p.warn, p.accent];

        for (r, chunk) in ws.chunks(per_row).enumerate() {
            if roomy && r > 0 {
                form.blank();
            }
            let badge_fg = row_accents[r % row_accents.len()];
            let mut spans = vec![Span::raw(" ".repeat(theme::GUTTER as usize))];
            for (i, word) in chunk.iter().enumerate() {
                if i > 0 {
                    spans.push(Span::styled(" ", Style::default().bg(p.card)));
                }
                let num = r * per_row + i + 1;
                let is_checksum = ws.len() == 25 && num == 25;
                let num_fg = if is_checksum { p.ok } else { badge_fg };
                let word_fg = if is_checksum { p.ok } else { p.text };
                let num_st = Style::default()
                    .fg(num_fg)
                    .bg(p.surface)
                    .add_modifier(Modifier::BOLD);
                let word_st = Style::default()
                    .fg(word_fg)
                    .bg(p.surface)
                    .add_modifier(Modifier::BOLD);
                spans.push(Span::styled(format!(" {num:02} "), num_st));
                let clipped = theme::clip(word, word_w);
                spans.push(Span::styled(format!("{clipped:<word_w$} "), word_st));
            }
            form.rows(spans);
        }
    }

    /// The `/seed` card: the password that stands between the terminal
    /// and the master secret, then the 25 words themselves. The words are
    /// the wallet, so this is the one card that is drawn as a warning.
    pub(super) fn draw_delete_account(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(dc) = &self.delete_account_card else {
            return None;
        };
        let w = area.width.min(64);
        let want = if self.note_get().is_some() { 11 } else { 9 };
        let h = area.height.min(want);
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        f.render_widget(Clear, card_area);
        let inner = card_border(f, card_area, "delete account", theme::err());
        let text_w = inner.width.saturating_sub(theme::GUTTER + 2) as usize;
        let mut form = Form::new(inner);
        form.set_focus(self.focus);
        let name = dc
            .label
            .as_deref()
            .map(|l| format!(" ({l})"))
            .unwrap_or_default();
        form.raw(
            &theme::clip(&format!("DELETE ACCOUNT #{}{name}", dc.account), text_w),
            theme::err().add_modifier(Modifier::BOLD),
        );
        form.raw(
            &theme::clip("enter the file password to confirm deletion", text_w),
            theme::muted(),
        );
        form.blank();
        form.field("password", Focus::DeleteAccountPassword, &dc.password, true);
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        form.hint("enter deletes · esc cancels");
        let (lines, cur) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cur
    }

    /// The `/rm` and `/rename` card: the file password stands between the
    /// shelf and deleting or renaming the only copy of those keys on the
    /// machine.
    pub(super) fn draw_wallet_file(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(card) = &self.wallet_file_card else {
            return None;
        };
        let (border, title, lead, verb, style) = match &card.action {
            WalletFileAction::Delete => (
                "delete wallet",
                format!("DELETE WALLET {}", card.name),
                "enter the file password to confirm deletion".to_string(),
                "deletes",
                theme::err(),
            ),
            WalletFileAction::Rename { to } => (
                "rename wallet",
                format!("RENAME WALLET {} → {}", card.name, to),
                "enter the file password to confirm rename".to_string(),
                "renames",
                theme::warn(),
            ),
        };
        let w = area.width.min(64);
        let want = if self.note_get().is_some() { 11 } else { 9 };
        let h = area.height.min(want);
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        f.render_widget(Clear, card_area);
        let inner = card_border(f, card_area, border, style);
        let text_w = inner.width.saturating_sub(theme::GUTTER + 2) as usize;
        let mut form = Form::new(inner);
        form.set_focus(self.focus);
        form.raw(
            &theme::clip(&title, text_w),
            style.add_modifier(Modifier::BOLD),
        );
        form.raw(&theme::clip(&lead, text_w), theme::muted());
        form.blank();
        form.field("password", Focus::WalletFilePassword, &card.password, true);
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        form.hint(&format!("enter {verb} · esc cancels"));
        let (lines, cur) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cur
    }

    pub(super) fn draw_seed(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(sc) = &self.seed_card else {
            return None;
        };
        let w = area.width.min(88);
        let inner_w = w.saturating_sub(2);
        let avail = (inner_w as usize).saturating_sub(theme::GUTTER as usize);
        let per_row: usize = if avail >= 79 {
            5
        } else if avail >= 59 {
            4
        } else if avail >= 41 {
            3
        } else if avail >= 24 {
            2
        } else {
            1
        };
        let words = self.seed_words.as_deref();
        let word_count = words.map_or(0, |s| s.split_whitespace().count());
        let rows = word_count.div_ceil(per_row);
        // Add airy spacing between pill rows whenever the terminal is tall
        // enough; drop it cleanly on short windows so nothing clips.
        let roomy = words.is_some() && area.height >= (rows as u16 * 2 + 8);
        let grid_rows = if roomy {
            rows.saturating_mul(2).saturating_sub(1)
        } else {
            rows
        };
        let want = match words {
            Some(_) => grid_rows as u16 + 9,
            None if self.note_get().is_some() => 11,
            None => 9,
        };
        let h = area.height.min(want);
        let tight = h < want;
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let border = if words.is_some() {
            theme::accent()
        } else {
            theme::border()
        };
        let inner = card_border(f, card_area, crate::i18n::tr("seed backup"), border);
        let text_w = inner.width.saturating_sub(theme::GUTTER + 2) as usize;
        let mut form = Form::new(inner);
        form.set_focus(self.focus);
        match words {
            None => {
                form.raw(
                    &theme::clip("THESE 25 WORDS RESTORE THIS WALLET", text_w),
                    theme::err().add_modifier(Modifier::BOLD),
                );
                form.raw(
                    &theme::clip(
                        "the file password again — anyone at this keyboard could read them",
                        text_w,
                    ),
                    theme::muted(),
                );
                form.blank();
                form.field("password", Focus::SeedPassword, &sc.password, true);
                if let Some((sev, msg)) = self.note_get() {
                    form.blank();
                    form.note(sev, msg);
                }
                form.blank();
                form.hint(crate::i18n::tr("enter reveals them · esc cancels"));
            }
            Some(words) => {
                form.raw(
                    &theme::clip("◆ BACK UP THESE 25 WORDS", text_w),
                    theme::err().add_modifier(Modifier::BOLD),
                );
                if !tight {
                    form.raw(
                        &theme::clip(
                            "anyone holding them owns the funds · word 25 is the checksum",
                            text_w,
                        ),
                        theme::muted(),
                    );
                    form.hairline();
                } else {
                    form.blank();
                }
                Self::push_seed_grid(&mut form, words, inner.width, roomy && !tight);
                if !tight {
                    form.hairline();
                }
                form.hint(crate::i18n::tr(
                    "c copies  ·  enter or esc puts the words away",
                ));
            }
        }
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cursor
    }

    /// The /open file list. A sliding window so a long wallet shelf
    /// never pushes the password field off screen.
    pub(super) fn draw_wallet_picker(&self, form: &mut Form) {
        const SHOWN: usize = 6;
        if self.wallet_files.is_empty() {
            form.dim(crate::i18n::tr("no wallet files yet — /create one"));
            return;
        }
        let sel = self.wallet_sel.min(self.wallet_files.len() - 1);
        let start = sel
            .saturating_sub(SHOWN - 1)
            .min(self.wallet_files.len().saturating_sub(SHOWN));
        form.blank();
        form.heading_count(crate::i18n::tr("wallets"), self.wallet_files.len());
        for (i, name) in self.wallet_files.iter().skip(start).take(SHOWN).enumerate() {
            let active = start + i == sel;
            let mut spans = form.lead();
            spans.push(Span::styled(
                if active {
                    theme::SEL.to_string()
                } else {
                    " ".to_string()
                },
                theme::accent_bold(),
            ));
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                theme::clip(name, 40),
                if active {
                    theme::accent_bold()
                } else {
                    theme::text()
                },
            ));
            form.rows(spans);
        }
    }

    // -- seed backup -----------------------------------------------------

    pub(super) fn draw_backup(&self, f: &mut Frame, area: Rect) {
        let words = self.pending_backup.as_deref().map_or("", String::as_str);
        // The one bordered box in the app: this gate is deliberately
        // modal, and a frame is the clearest way to say "stop here".
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme::accent())
            .style(theme::card())
            .title(Span::styled(
                format!(" {} ", crate::i18n::tr("seed backup")),
                theme::err().add_modifier(Modifier::BOLD),
            ))
            .padding(Padding::horizontal(2));
        let inner = block.inner(area);
        let mut form = Form::new(inner);
        form.raw(
            "◆ BACK UP THESE 25 WORDS",
            theme::err().add_modifier(Modifier::BOLD),
        );
        form.raw(
            if self.backup_passphrase {
                "shown once, never again — restoring also needs your passphrase"
            } else {
                "shown once, never again — word 25 is the checksum · no file holds them"
            },
            if self.backup_passphrase {
                theme::err()
            } else {
                theme::muted()
            },
        );
        let roomy = inner.height >= 17;
        if roomy {
            form.hairline();
        } else {
            form.blank();
        }
        Self::push_seed_grid(&mut form, words, inner.width, roomy);
        if roomy {
            form.hairline();
        } else {
            form.blank();
        }
        form.hint(
            "c copies  ·  enter — i wrote them down (the wallet file is encrypted, but paper wins)",
        );
        let (lines, _) = form.finish();
        f.render_widget(block, area);
        f.render_widget(Paragraph::new(lines), inner);
    }

    // -- panes -----------------------------------------------------------
}
