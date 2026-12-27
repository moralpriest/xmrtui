//! Overlay pickers and help card rendering (`impl App`).

use super::*;

impl App {
    pub(super) fn draw_keys_card(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        if let Some(card_data) = self.keys_card.as_ref() {
            let w = 78u16.min(area.width);
            let h = 13u16.min(area.height);
            let rect = Rect::new(
                area.x + area.width.saturating_sub(w) / 2,
                area.y + area.height.saturating_sub(h) / 2,
                w,
                h,
            );
            f.render_widget(Clear, rect);
            let inner = card(f, rect, "keys");
            let mut form = Form::new(inner);
            let max_w = inner.width.saturating_sub(14) as usize;
            form.kv(
                "address",
                &theme::clip(&card_data.address, max_w),
                theme::text(),
            );
            form.blank();
            form.kv("view key", &card_data.view_hex, theme::accent_soft());
            match card_data.spend_hex.as_deref() {
                Some(spend) => form.kv("spend key", spend, theme::err()),
                None => form.kv("spend key", "none (watch-only)", theme::muted()),
            }
            form.blank();
            form.dim("never share your spend key — closing wipes it from screen");
            form.dim("b backup  ·  v copy view key  ·  s copy spend key  ·  esc close");
            if let Some((sev, msg)) = self.note_get() {
                form.blank();
                form.note(sev, msg);
            }
            let (lines, _) = form.finish();
            f.render_widget(Paragraph::new(lines), inner);
            return None;
        }
        let auth = self.keys_auth.as_ref()?;
        let w = area.width.min(68);
        let want = if self.note_get().is_some() { 11 } else { 9 };
        let h = area.height.min(want);
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        f.render_widget(Clear, rect);
        let inner = card(f, rect, "keys");
        let text_w = inner.width.saturating_sub(theme::GUTTER + 2) as usize;
        let mut form = Form::new(inner);
        form.set_focus(self.focus);
        form.raw(
            &theme::clip("PRIVATE VIEW AND SPEND KEYS", text_w),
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
        form.field("password", Focus::KeysPassword, &auth.password, true);
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        form.hint(crate::i18n::tr("enter reveals them · esc cancels"));
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cursor
    }

    pub(super) fn draw_account_picker(&self, f: &mut Frame, area: Rect) {
        let Some(picker) = self.account_picker.as_ref() else {
            return;
        };
        let total = picker.rows.len() + 1;
        let w = 54u16.min(area.width);
        let h = (total as u16 + 5).min(area.height);
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        f.render_widget(Clear, rect);
        let inner = card(f, rect, "accounts");
        let mut form = Form::new(inner);
        for (i, row) in picker.rows.iter().enumerate() {
            let selected = i == picker.sel;
            let active = row.index == self.view.active_account;
            let row_y = inner.y + form.lines.len() as u16;
            if row_y < inner.bottom() {
                self.hit(Rect::new(inner.x, row_y, inner.width, 1), Hit::Account(i));
            }
            let marker = if active { "● " } else { "  " };
            let name =
                row.label
                    .as_deref()
                    .unwrap_or(if row.index == 0 { "primary" } else { "unnamed" });
            let bal = format!("{} XMR", self.xmr(row.balance));
            let line = format!("{marker}#{}  {:<16}  {bal}", row.index, name);
            if selected {
                form.lines.push(Line::from(Span::styled(
                    format!(" {line:<w$}", w = inner.width.saturating_sub(1) as usize),
                    theme::accent_bold().bg(theme::palette().surface),
                )));
            } else {
                form.lines
                    .push(Line::from(Span::styled(format!(" {line}"), theme::text())));
            }
        }
        // Final row: "+ new account"
        let new_idx = picker.rows.len();
        let row_y = inner.y + form.lines.len() as u16;
        if row_y < inner.bottom() {
            self.hit(
                Rect::new(inner.x, row_y, inner.width, 1),
                Hit::Account(new_idx),
            );
        }
        let new_line = "  + new account";
        if picker.sel == new_idx {
            form.lines.push(Line::from(Span::styled(
                format!(
                    " {new_line:<w$}",
                    w = inner.width.saturating_sub(1) as usize
                ),
                theme::ok()
                    .add_modifier(Modifier::BOLD)
                    .bg(theme::palette().surface),
            )));
        } else {
            form.lines.push(Line::from(Span::styled(
                format!(" {new_line}"),
                theme::ok(),
            )));
        }
        form.blank();
        form.dim("↑↓ pick · enter switch/create · d delete · esc close");
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
    }

    pub(super) fn draw_lang_picker(&self, f: &mut Frame, area: Rect) {
        let Some(picker) = self.lang_picker else {
            return;
        };
        let langs = crate::i18n::ALL;
        let w = 36u16.min(area.width);
        let h = (langs.len() as u16 + 4).min(area.height);
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        f.render_widget(Clear, rect);
        let inner = card(f, rect, crate::i18n::t("card.language"));
        let mut form = Form::new(inner);
        for (i, &lang) in langs.iter().enumerate() {
            let selected = i == picker.sel;
            let row_y = inner.y + form.lines.len() as u16;
            if row_y < inner.bottom() {
                self.hit(Rect::new(inner.x, row_y, inner.width, 1), Hit::Lang(i));
            }
            let marker = if selected { "● " } else { "  " };
            let line = format!("{marker}{}  {}", lang.code(), lang.name());
            if selected {
                form.lines.push(Line::from(Span::styled(
                    format!(" {line:<w$}", w = inner.width.saturating_sub(1) as usize),
                    theme::accent_bold().bg(theme::palette().surface),
                )));
            } else {
                form.lines
                    .push(Line::from(Span::styled(format!(" {line}"), theme::text())));
            }
        }
        form.blank();
        form.dim(crate::i18n::tr("↑↓ preview · enter apply · esc cancel"));
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
    }

    pub(super) fn draw_fee_picker(&self, f: &mut Frame, area: Rect) {
        let Some(picker) = self.fee_picker else {
            return;
        };
        let levels = wallet::FeeLevel::ALL;
        let w = 48u16.min(area.width);
        let h = (levels.len() as u16 + 4).min(area.height);
        if area.height < 5 || area.width < 24 {
            return;
        }
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        f.render_widget(Clear, rect);
        let inner = card(f, rect, crate::i18n::t("card.fee"));
        let mut form = Form::new(inner);
        for (i, &level) in levels.iter().enumerate() {
            let selected = i == picker.sel;
            let row_y = inner.y + form.lines.len() as u16;
            if row_y < inner.bottom() {
                self.hit(Rect::new(inner.x, row_y, inner.width, 1), Hit::Fee(i));
            }
            let marker = if selected { "● " } else { "  " };
            let line = format!("{marker}{}", level.name());
            if selected {
                form.lines.push(Line::from(Span::styled(
                    format!(" {line:<w$}", w = inner.width.saturating_sub(1) as usize),
                    theme::accent_bold().bg(theme::palette().surface),
                )));
            } else {
                form.lines
                    .push(Line::from(Span::styled(format!(" {line}"), theme::text())));
            }
        }
        form.blank();
        form.dim(crate::i18n::tr("↑↓ preview · enter apply · esc cancel"));
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
    }

    pub(super) fn draw_network_picker(&self, f: &mut Frame, area: Rect) {
        let Some(picker) = self.network_picker else {
            return;
        };
        let w = 48u16.min(area.width);
        let h = 7u16.min(area.height);
        if area.height < 5 || area.width < 24 {
            return;
        }
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        f.render_widget(Clear, rect);
        let inner = card(f, rect, crate::i18n::t("card.network"));
        let mut form = Form::new(inner);
        for i in 0..3 {
            let selected = i == picker.sel;
            let row_y = inner.y + form.lines.len() as u16;
            if row_y < inner.bottom() {
                self.hit(Rect::new(inner.x, row_y, inner.width, 1), Hit::Network(i));
            }
            let marker = if selected { "● " } else { "  " };
            let line = format!("{marker}{}", nodes::name(i));
            if selected {
                form.lines.push(Line::from(Span::styled(
                    format!(" {line:<w$}", w = inner.width.saturating_sub(1) as usize),
                    theme::accent_bold().bg(theme::palette().surface),
                )));
            } else {
                form.lines
                    .push(Line::from(Span::styled(format!(" {line}"), theme::text())));
            }
        }
        form.blank();
        form.dim(crate::i18n::tr("↑↓ preview · enter apply · esc cancel"));
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
    }

    pub(super) fn draw_theme_picker(&self, f: &mut Frame, area: Rect) {
        let Some(picker) = self.theme_picker else {
            return;
        };
        let names: Vec<&str> = theme::names().collect();
        // Never wider than the body it is drawn over: a card that starts
        // past the last column panics inside ratatui when it writes a row.
        let w = area.width.saturating_sub(4).clamp(24, 48).min(area.width);
        // Two rows of chrome (title + hint) plus the names, capped so the
        // card always fits the body it is drawn over.
        let h = (names.len() as u16 + 4).min(area.height);
        if names.is_empty() || area.height < 5 {
            return;
        }
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, rect, crate::i18n::t("card.themes"));
        let mut form = Form::new(inner);
        // Bottom row is the hint, so the list gets what is left.
        let list_rows = (inner.height.saturating_sub(2) as usize).max(1);
        let top = (picker.sel + 1)
            .saturating_sub(list_rows)
            .min(names.len().saturating_sub(list_rows.min(names.len())));
        for (i, name) in names.iter().enumerate().skip(top).take(list_rows) {
            let active = i == picker.sel;
            let (row_st, swatch_gap) = if active {
                (theme::chip(), theme::chip())
            } else {
                (theme::text(), theme::muted())
            };
            let mut spans = vec![Span::styled(
                format!(" {} {name:<17}", if active { theme::SEL } else { " " }),
                row_st,
            )];
            // Each row previews its own accent/ok/err, so the list is
            // readable as colour before anything is applied.
            if let Some(p) = theme::at(i) {
                for (n, c) in [p.accent, p.ok, p.err].iter().enumerate() {
                    if n > 0 {
                        spans.push(Span::styled(" ", swatch_gap));
                    }
                    spans.push(Span::styled("██", Style::default().fg(*c)));
                }
            }
            if active {
                let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
                spans.push(Span::styled(
                    " ".repeat((inner.width as usize).saturating_sub(used)),
                    theme::chip(),
                ));
            }
            // One row per name: clicking it is the same as arrowing to
            // it, and the next frame shows that palette as the preview.
            self.hit(Rect::new(inner.x, form.y, inner.width, 1), Hit::Theme(i));
            form.rows(spans);
        }
        form.blank();
        let hint = if names.len() > list_rows {
            format!(
                "{}/{}  ·  ↑↓ preview · enter apply · esc cancel",
                picker.sel + 1,
                names.len()
            )
        } else {
            "↑↓ preview · enter apply · esc cancel".to_string()
        };
        form.dim(&hint);
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        render_scrollbar(f, inner, names.len(), picker.sel);
    }

    /// The `/fiat` list: every currency the quote can be in, each shown
    /// with the symbol it will actually print. A code alone says nothing
    /// to most people about which dollar sign they will get, and `CA$`
    /// beside `A$` is the only place that difference is free to see.
    /// The swap form's asset list. Every row names the chain as well as
    /// the ticker, because that is the choice a swap actually makes.
    pub(super) fn draw_asset_picker(&self, f: &mut Frame, area: Rect) {
        let Some(picker) = self.asset_picker.as_ref() else {
            return;
        };
        let rows = self.asset_rows();
        if area.height < 5 || area.width < 30 {
            return;
        }
        let side = match picker.side {
            SwapSide::Sell => crate::i18n::tr("sell"),
            SwapSide::Buy => crate::i18n::tr("buy"),
        };
        let w = area.width.saturating_sub(4).clamp(30, 60);
        // A window shorter than the card's minimum gets the window: a
        // clamp whose floor is above the area panics outright.
        let h = (rows.len() as u16 + 5).clamp(8.min(area.height), area.height);
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(
            f,
            rect,
            &format!("{} · {}", side, crate::i18n::tr("asset and chain")),
        );
        let mut form = Form::new(inner);
        let list_rows = (inner.height.saturating_sub(3) as usize).max(1);
        let mut filter = vec![
            Span::styled(format!(" {}  ", crate::i18n::tr("filter")), theme::muted()),
            Span::styled("› ", theme::muted()),
        ];
        if picker.query.is_empty() {
            filter.push(Span::styled(
                crate::i18n::tr("ticker, name or chain"),
                theme::muted(),
            ));
        } else {
            filter.push(Span::styled(picker.query.clone(), theme::text()));
        }
        form.rows(filter);
        if rows.is_empty() {
            form.rows(vec![Span::styled(
                format!(
                    "          {}",
                    crate::i18n::tr("nothing matches — cyphergoat does not trade it")
                ),
                theme::muted(),
            )]);
        }
        let top = picker
            .sel
            .saturating_sub(list_rows.saturating_sub(1))
            .min(rows.len().saturating_sub(list_rows.min(rows.len())));
        for (i, asset) in rows.iter().enumerate().skip(top).take(list_rows) {
            let active = i == picker.sel;
            let row_st = if active { theme::chip() } else { theme::text() };
            // The chain column is the one that changes between two rows
            // of the same ticker, so it carries the accent that keeps it
            // from reading as more of the name.
            let net_st = if active {
                theme::chip()
            } else {
                theme::accent()
            };
            let name_st = if active {
                theme::chip()
            } else {
                theme::muted()
            };
            let ticker = asset.ticker.to_uppercase();
            let tick_st = if active {
                theme::chip()
            } else {
                asset_style(&asset.ticker)
            };
            let net = network_name(&asset.network);
            let mut spans = vec![
                Span::styled(
                    format!(" {} ", if active { theme::SEL } else { " " }),
                    row_st,
                ),
                Span::styled(format!("{:<6}", theme::clip(&ticker, 6)), tick_st),
                Span::styled(format!("{:<20}", theme::clip(&asset.name, 20)), name_st),
                // A single-chain asset says its chain anyway: the
                // column is a column, and a gap there reads as
                // "unknown network" rather than "not applicable".
                Span::styled(theme::clip(&net, 14), net_st),
            ];
            if active {
                let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
                spans.push(Span::styled(
                    " ".repeat((inner.width as usize).saturating_sub(used)),
                    theme::chip(),
                ));
            }
            // One row per asset: a click is Enter on the row under the
            // pointer, the same as the arrow keys plus Enter.
            self.hit(Rect::new(inner.x, form.y, inner.width, 1), Hit::Asset(i));
            form.rows(spans);
        }
        form.blank();
        let esc = if picker.query.is_empty() {
            crate::i18n::tr("esc close")
        } else {
            crate::i18n::tr("esc clear")
        };
        form.dim(&crate::trf!(
            " {}/{} · enter take · ↑↓ move · {}",
            if rows.is_empty() { 0 } else { picker.sel + 1 },
            rows.len(),
            esc
        ));
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        render_scrollbar(
            f,
            Rect::new(
                inner.x,
                inner.y,
                inner.width,
                inner.height.saturating_sub(1),
            ),
            rows.len(),
            picker.sel,
        );
    }

    /// The receive-to list: the wallet's own addresses and the row that
    /// hands out a new one, so a subaddress is one Enter away from the
    /// form that pays it.
    pub(super) fn draw_payout_picker(&self, f: &mut Frame, area: Rect) {
        let Some(picker) = self.payout_picker else {
            return;
        };
        let rows = self.payout_rows();
        if area.height < 5 || area.width < 30 {
            return;
        }
        let w = area.width.saturating_sub(4).clamp(30, 60);
        let h = (rows.len() as u16 + 4).clamp(6.min(area.height), area.height);
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, rect, crate::i18n::tr("receive to · own address"));
        let mut form = Form::new(inner);
        let list_rows = (inner.height.saturating_sub(2) as usize).max(1);
        let top = picker
            .sel
            .saturating_sub(list_rows.saturating_sub(1))
            .min(rows.len().saturating_sub(list_rows.min(rows.len())));
        for (i, (label, choice)) in rows.iter().enumerate().skip(top).take(list_rows) {
            let active = i == picker.sel;
            let row_st = if active { theme::chip() } else { theme::text() };
            let mark = if active { theme::SEL } else { " " };
            let mut spans = vec![Span::styled(
                match choice {
                    PayoutChoice::Address(_) => format!(" {mark} {label}"),
                    // The action row is set apart: it is the one row that
                    // changes the wallet rather than picking from it.
                    PayoutChoice::New => {
                        format!(" {mark} {label}  ·  hands out 0/{}", self.view.known + 1)
                    }
                },
                row_st,
            )];
            if active {
                let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
                spans.push(Span::styled(
                    " ".repeat((inner.width as usize).saturating_sub(used)),
                    theme::chip(),
                ));
            }
            // A click takes the row, including `+ new subaddress`.
            self.hit(Rect::new(inner.x, form.y, inner.width, 1), Hit::Payout(i));
            form.rows(spans);
        }
        form.dim(&crate::trf!(
            " {}/{} · enter take · ↑↓ move · esc close",
            picker.sel + 1,
            rows.len()
        ));
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
    }

    pub(super) fn draw_fiat_picker(&self, f: &mut Frame, area: Rect) {
        let Some(picker) = self.fiat_picker.as_ref() else {
            return;
        };
        let rows = self.fiat_rows();
        if area.height < 5 || area.width < 30 {
            return;
        }
        let w = area.width.saturating_sub(4).clamp(28, 54);
        let h = (rows.len() as u16 + 6).min(area.height);
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, rect, crate::i18n::tr("fiat"));
        let mut form = Form::new(inner);
        // A row to type into, then the list, then the hint. Fifty
        // currencies do not fit a terminal, so the rows scroll with the
        // highlight rather than shrinking to an unreadable height.
        let list_rows = (inner.height.saturating_sub(3) as usize).max(1);
        let query = self.fiat_query();
        let mut filter = vec![
            Span::styled(format!(" {}  ", crate::i18n::tr("filter")), theme::muted()),
            Span::styled("› ", theme::muted()),
        ];
        if query.is_empty() {
            filter.push(Span::styled(
                crate::i18n::tr("type a code or name"),
                theme::muted(),
            ));
        } else {
            filter.push(Span::styled(query.to_string(), theme::text()));
        }
        form.rows(filter);
        if rows.is_empty() {
            form.rows(vec![Span::styled(
                format!("          {}", crate::i18n::tr("no currency matches")),
                theme::muted(),
            )]);
        }
        let top = picker
            .sel
            .saturating_sub(list_rows.saturating_sub(1))
            .min(rows.len().saturating_sub(list_rows.min(rows.len())));
        for (i, (code, prefix, name)) in rows.iter().enumerate().skip(top).take(list_rows) {
            let active = i == picker.sel;
            // A pinned row is the only thing about the order a reader
            // cannot see for themselves, so it says so in the margin.
            let pinned = self.fiat_favorites.contains(code);
            let row_st = if active { theme::chip() } else { theme::text() };
            // The prefix against a sample amount: what the label prints,
            // rather than a symbol that has to be imagined.
            // Right-aligned, because a prefix is one to four characters
            // wide: flush left, `$` and `CHF ` would put the digits and
            // every name after them in a different column per row.
            let sample = format!("{prefix}1,234.56");
            let pad = 12usize.saturating_sub(sample.chars().count());
            let sym_st = if active {
                theme::chip()
            } else {
                fiat_style(code)
            };
            let flag = fiat_flag(code).unwrap_or("  ");
            let mut spans = vec![
                Span::styled(
                    format!(
                        " {} {}{} {flag} {code:<3}  {}",
                        if active { theme::SEL } else { " " },
                        if pinned { "★" } else { "☆" },
                        // The arrow already says which row Enter would take;
                        // the dot keeps saying which one is in use once the
                        // highlight has moved on.
                        if !active && picker.current == Some(*code) {
                            "•"
                        } else {
                            " "
                        },
                        " ".repeat(pad),
                    ),
                    row_st,
                ),
                Span::styled(format!("{prefix}1,234.56"), sym_st),
                Span::styled(format!("  {name}"), row_st),
            ];
            if active {
                let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
                spans.push(Span::styled(
                    " ".repeat((inner.width as usize).saturating_sub(used)),
                    theme::chip(),
                ));
            }
            // One row per currency: clicking it is Enter on that row.
            self.hit(Rect::new(inner.x, form.y, inner.width, 1), Hit::Fiat(i));
            // The star is a second target on the same row, registered
            // after the row so it wins where they overlap: clicking it
            // pins without quoting, which is what a searched-for row is
            // usually wanted for.
            self.hit(Rect::new(inner.x + 2, form.y, 3, 1), Hit::FiatStar(i));
            form.rows(spans);
        }
        form.blank();
        // The sort and pin actions are also words on the hint row, so a
        // mouse can do everything the keyboard can.
        let esc = if query.is_empty() {
            "esc close"
        } else {
            "esc clear"
        };
        let head = format!(
            "{}/{} · enter · ",
            if rows.is_empty() { 0 } else { picker.sel + 1 },
            rows.len()
        );
        // Name the key that works right now: the chord while typing, the
        // plain letter once the search can no longer take it. A hint that
        // says `p` while `p` is a search letter would be a lie.
        let pin = if self.fiat_command_letter('p') {
            "p pin"
        } else {
            "^p pin"
        };
        let sort = format!(
            "{} sort {}",
            if self.fiat_command_letter('s') {
                "s"
            } else {
                "^s"
            },
            if self.fiat_alpha() { "a–z" } else { "pins" }
        );
        let pin_x = inner.x + head.chars().count() as u16;
        let sort_x = pin_x + pin.chars().count() as u16 + 3;
        let hint_y = form.y;
        self.hit(
            Rect::new(pin_x, hint_y, pin.chars().count() as u16, 1),
            Hit::FiatPin,
        );
        self.hit(
            Rect::new(sort_x, hint_y, sort.chars().count() as u16, 1),
            Hit::FiatSort,
        );
        form.rows(vec![
            Span::styled(head, theme::muted()),
            Span::styled(pin, theme::muted()),
            Span::styled(" · ", theme::muted()),
            Span::styled(sort, theme::muted()),
            Span::styled(format!(" · {esc}"), theme::muted()),
        ]);
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        render_scrollbar(
            f,
            Rect::new(
                inner.x,
                inner.y,
                inner.width,
                inner.height.saturating_sub(1),
            ),
            rows.len(),
            picker.sel,
        );
    }

    pub(super) fn draw_contact_picker(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let picker = self.contact_picker?;
        if area.height < 5 || area.width < 30 {
            return None;
        }
        let w = area.width.saturating_sub(4).clamp(30, 62);
        let h = if self.contact_add.is_some() {
            9u16
        } else {
            self.contacts.len() as u16 + 5
        }
        .min(area.height);
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, rect, crate::i18n::tr("contacts"));
        if let Some(new) = self.contact_add.as_ref() {
            let mut form = Form::new(inner);
            form.set_focus(self.focus);
            form.field(
                crate::i18n::tr("name"),
                Focus::ContactName,
                &new.name,
                false,
            );
            form.field(
                crate::i18n::tr("address"),
                Focus::ContactAddr,
                &new.addr,
                false,
            );
            form.blank();
            form.hint(crate::i18n::tr("tab field  enter  esc back"));
            let (lines, cursor) = form.finish();
            f.render_widget(Paragraph::new(lines), inner);
            return cursor;
        }
        let mut form = Form::new(inner);
        if self.contacts.is_empty() {
            form.dim(crate::i18n::tr("no contacts on this network yet"));
            form.blank();
            form.hint(crate::i18n::tr("press a to add a contact · esc close"));
        } else {
            let list_rows = (inner.height.saturating_sub(2) as usize).max(1);
            let top = picker.sel.saturating_sub(list_rows.saturating_sub(1)).min(
                self.contacts
                    .len()
                    .saturating_sub(list_rows.min(self.contacts.len())),
            );
            // The address column starts after the longest name on screen,
            // capped so one pasted paragraph cannot push every address
            // off the card.
            let name_w = self
                .contacts
                .iter()
                .map(|c| c.name.chars().count())
                .max()
                .unwrap_or(0)
                .min(24);
            let addr_w = (inner.width as usize).saturating_sub(name_w + 7).max(8);
            for (i, c) in self.contacts.iter().enumerate().skip(top).take(list_rows) {
                let active = i == picker.sel;
                form.rows(vec![Span::styled(
                    format!(
                        " {} {:<name_w$}  {}",
                        if active { theme::SEL } else { " " },
                        theme::clip(&c.name, name_w),
                        theme::clip(&c.address, addr_w),
                    ),
                    if active { theme::chip() } else { theme::text() },
                )]);
            }
            form.blank();
            form.hint(if self.pane == Pane::Send {
                crate::i18n::tr("↑↓ pick · a add · enter fills the destination · esc close")
            } else {
                crate::i18n::tr("↑↓ pick · a add · enter copies the address · esc close")
            });
        }
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        render_scrollbar(f, inner, self.contacts.len(), picker.sel);
        None
    }

    pub(super) fn draw_help(&self, f: &mut Frame, area: Rect) {
        let inner = card(f, area, crate::i18n::tr("keys"));
        let mut form = Form::new(inner);
        for (k1, d1, k2, d2) in HELP {
            form.help_row(k1, crate::i18n::tr(d1), k2, crate::i18n::tr(d2));
        }
        form.blank();
        form.heading(crate::i18n::tr("Quick shortcuts & new tools"));
        form.help_row("1-8", "switch pane", "`", "toggle debug drawer");
        form.help_row("/account", "account picker", "/keys", "view & spend keys");
        form.help_row("/lang", "language picker", "/miner", "solo / pool (p)");
        form.blank();
        form.heading(crate::i18n::tr("Before a wallet is open"));
        for (k1, d1, k2, d2) in HELP_LOCK {
            form.help_row(k1, crate::i18n::tr(d1), k2, crate::i18n::tr(d2));
        }
        form.blank();
        form.dim(crate::i18n::tr("? or esc closes this"));
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
    }

    pub(super) fn hairline(&self, area: Rect) -> Paragraph<'static> {
        Paragraph::new(Line::from(Span::styled(
            theme::HAIRLINE.to_string().repeat(area.width as usize),
            theme::rule(),
        )))
    }
}
