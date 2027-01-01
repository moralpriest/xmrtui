use super::*;

impl App {
    /// One row per unspent output: the coin control screen.
    ///
    /// Freezing is written to the wallet file and keeps the coin out of
    /// automatic sends and sweeps; picking is an intention for the next
    /// send and dies with the session. Both act on the key image, so a
    /// rescan that renumbers the wallet does not move a freeze onto a
    /// different coin.
    pub(super) fn draw_outputs(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let inner = card(f, area, crate::i18n::t("card.outputs"));
        let rows = Layout::vertical([Constraint::Min(3), Constraint::Length(5)]).split(inner);
        let widths = [
            Constraint::Length(19),
            Constraint::Length(10),
            Constraint::Length(12),
            Constraint::Length(14),
            Constraint::Length(8),
            Constraint::Length(6),
        ];
        let header = Row::new(vec![
            crate::i18n::tr("amount"),
            crate::i18n::tr("height"),
            crate::i18n::tr("name"),
            crate::i18n::tr("address"),
            crate::i18n::tr("state"),
            crate::i18n::tr("pick"),
        ])
        .style(theme::muted());
        let items: Vec<Row> = self
            .view
            .outputs
            .iter()
            .map(|o| {
                let picked = self.out_picked.contains(&o.key_image);
                let base = if o.frozen {
                    theme::muted()
                } else {
                    theme::text()
                };
                let label_text = if self.stealth && !o.label.is_empty() {
                    HIDDEN.to_string()
                } else {
                    o.label.clone()
                };
                let sub_text = wallet::sub_label_named(
                    o.subaddress,
                    if self.stealth {
                        None
                    } else {
                        o.subaddress
                            .and_then(|i| self.view.labels.get(&i))
                            .map(String::as_str)
                    },
                );
                Row::new(vec![
                    Cell::from(Span::styled(format!("{} XMR", self.xmr(o.amount)), base)),
                    Cell::from(Span::styled(theme::num(o.height), theme::muted())),
                    Cell::from(Span::styled(
                        label_text,
                        if o.label.is_empty() || self.stealth {
                            theme::muted()
                        } else {
                            theme::text()
                        },
                    )),
                    Cell::from(Span::styled(sub_text, theme::muted())),
                    Cell::from(Span::styled(
                        if o.frozen {
                            crate::i18n::tr("frozen")
                        } else {
                            ""
                        },
                        theme::accent_soft(),
                    )),
                    Cell::from(Span::styled(
                        if picked { theme::TICK } else { "" },
                        theme::ok().add_modifier(Modifier::BOLD),
                    )),
                ])
                .style(base)
            })
            .collect();
        let table = Table::new(items, widths)
            .header(header)
            .column_spacing(1)
            .highlight_symbol(Span::styled(
                format!("{} ", theme::SEL),
                theme::accent_bold(),
            ))
            .row_highlight_style(
                Style::default()
                    .bg(theme::palette().surface)
                    .add_modifier(Modifier::BOLD),
            );
        let mut state = TableState::default();
        state.select(
            (!self.view.outputs.is_empty()).then(|| self.out_sel.min(self.view.outputs.len() - 1)),
        );
        f.render_stateful_widget(table, rows[0], &mut state);
        render_scrollbar(f, rows[0], self.view.outputs.len(), self.out_sel);

        let mut form = Form::new(rows[1]);
        form.hairline();
        if self.view.outputs.is_empty() {
            form.dim(crate::i18n::tr("no unspent outputs yet"));
        } else {
            let picked_total: u64 = self
                .view
                .outputs
                .iter()
                .filter(|o| self.out_picked.contains(&o.key_image))
                .map(|o| o.amount)
                .sum();
            form.kv(
                crate::i18n::tr("picked"),
                &if self.out_picked.is_empty() {
                    crate::i18n::tr("none — sends pick automatically").to_string()
                } else {
                    format!(
                        "{} {} · {} XMR",
                        self.out_picked.len(),
                        if self.out_picked.len() == 1 {
                            crate::i18n::tr("output")
                        } else {
                            crate::i18n::tr("outputs")
                        },
                        self.xmr(picked_total)
                    )
                },
                theme::text(),
            );
            form.kv(
                crate::i18n::tr("frozen"),
                &crate::trf!(
                    "{} XMR — kept out of automatic sends and sweeps",
                    self.xmr(self.view.frozen_balance)
                ),
                theme::muted(),
            );
        }
        form.hint(crate::i18n::tr(
            "↑↓ row  ·  r name  ·  f freeze/thaw  ·  s pick for send  ·  esc back",
        ));
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), rows[1]);
        None
    }

    /// Address on the left, QR on the right. A 95-character address needs
    /// a ~41x21 QR, which does not fit *under* the text in a 24-row
    /// terminal — so the two share the pane side by side, and only a
    /// narrow terminal stacks them.
    pub(super) fn draw_receive(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        // The address being handed out, which is a subaddress as soon as
        // one exists: that is the whole point of the pane, and the main
        // address is one ↑ away.
        let addr = if self.view.receive_address.is_empty() {
            &self.view.address
        } else {
            &self.view.receive_address
        };
        // Encode before laying out: the payload's length picks the QR
        // version, and a request link is ~30 bytes more than an address,
        // which is one version wider. A fixed column silently dropped the
        // code the moment it outgrew it, so the column is the code's own
        // width (quiet zone included) instead.
        // The request link when there is one: it still starts with the
        // address, so a scanner that ignores the suffix pays the right
        // place.
        let request = self.receive_request();
        let payload = request.as_deref().unwrap_or(addr);
        // The card's inner height is what the code has to fit in. When
        // only the trimmed code fits, it is drawn as a white panel on the
        // full body height instead of inside a card: the border would sit
        // against the modules, and a code with no margin is not scannable.
        // The panel's spare row and column are that margin.
        let room = area.height.saturating_sub(2) as usize;
        let (rows, panel) = if self.stealth {
            (None, false)
        } else {
            match qr_rows(payload) {
                Some(full) if full.len() <= room => (Some(full), false),
                _ => match qr_rows_quiet(payload, false) {
                    Some(tight) if tight.len() + 2 <= area.height as usize => (Some(tight), true),
                    tight => (tight, false),
                },
            }
        };
        let qr_cols = rows
            .as_ref()
            .map(|r| qr_width(r))
            .filter(|w| *w > 0)
            .unwrap_or(48);
        // The card's two border columns are on top of the code's width.
        let card_cols = qr_cols + 2;
        let (text_rect, qr_rect) = if area.width >= 28 + card_cols {
            let c = Layout::horizontal([
                Constraint::Min(0),
                Constraint::Length(2),
                Constraint::Length(card_cols),
            ])
            .split(area);
            (c[0], Some(c[2]))
        } else {
            (area, None)
        };
        let text_area = card(f, text_rect, crate::i18n::tr("receive"));
        let mut form = Form::new(text_area);
        form.kv(
            crate::i18n::tr("address"),
            &self.receive_label(),
            theme::muted(),
        );
        // The QR is off under stealth: it is the address, just harder to
        // read, and a camera pointed at the screen defeats the mask.
        let addr = self.addr(addr);
        if addr.is_empty() {
            form.blank();
            form.dim(crate::i18n::tr("no address yet"));
        } else {
            // Fixed chunks rather than word wrap: a Monero address is
            // read aloud and copied in pieces, so the pieces line up
            // under the value column.
            let w = ((text_area.width as usize).saturating_sub(VALUE_X as usize)).clamp(8, 40);
            for chunk in char_chunks(&addr, w) {
                form.value(&chunk, theme::text());
            }
        }
        // A request is the address plus an amount: the QR then carries a
        // `monero:…?tx_amount=` link, so the payer's wallet fills the
        // number in instead of being told it separately. It is a request
        // and not a holding, so it is never saved and the amount is
        // masked under stealth with everything else.
        if let Some(amount) = self.recv_amount.filter(|p| *p > 0) {
            form.kv(
                crate::i18n::tr("request"),
                &format!("{} XMR", self.xmr(amount)),
                theme::ok(),
            );
        }
        // Which address actually holds the money. A subaddress that a CLI
        // handed out is invisible otherwise: the balance above is one
        // number, and sending spends from all of them. Funded addresses
        // come first, then the rest of the user's own at zero.
        form.hairline();
        form.heading(crate::i18n::tr("holdings"));
        let mut listed: Vec<(Option<(u32, u32)>, u64)> = self
            .view
            .holdings
            .iter()
            .filter(|h| h.amount > 0)
            .map(|h| (h.subaddress, h.amount))
            .collect();
        // With no subaddresses and no money, the empty message says more
        // than a lone "main 0".
        if !listed.is_empty() || self.view.known > 0 {
            let empty: Vec<_> = std::iter::once(None)
                .chain((1..=self.view.known).map(|i| Some((0, i))))
                .filter(|a| listed.iter().all(|(funded, _)| funded != a))
                .map(|a| (a, 0))
                .collect();
            listed.extend(empty);
        }
        if listed.is_empty() {
            form.dim(crate::i18n::tr("nothing on any address yet"));
        } else {
            // Whatever the pane has left once the three rows below the
            // list are spoken for, one of them going to the position line
            // when the list does not fit.
            let room = (text_area.height as usize).saturating_sub(form.lines.len() + 3);
            let visible = if listed.len() <= room {
                listed.len()
            } else {
                room.saturating_sub(1).max(1)
            };
            let start = self.hold_scroll.get().min(listed.len() - visible);
            self.hold_scroll.set(start);
            self.hold_rows.set(visible);
            for &(subaddress, amount) in listed.iter().skip(start).take(visible) {
                form.kv(
                    &wallet::sub_label_named(
                        subaddress,
                        if self.stealth {
                            None
                        } else {
                            subaddress
                                .and_then(|i| self.view.labels.get(&i))
                                .map(String::as_str)
                        },
                    ),
                    &format!("{} XMR", self.xmr(amount)),
                    if amount > 0 {
                        theme::text()
                    } else {
                        theme::muted()
                    },
                );
            }
            if listed.len() > visible {
                let more = crate::trf!("+{} more", listed.len() - visible);
                form.dim(&format!("{more}  ·  PgUp/PgDn"));
            }
        }
        // One line on how to get another one: an address handed to a
        // person is theirs to keep, so a second payer gets a second one.
        // One line on how to get another one, and where you are among the
        // ones that exist. `known` counts addresses the chain already
        // shows as well as ones handed out here: a wallet restored from a
        // CLI seed can reuse its old addresses instead of minting a new
        // one next to them.
        form.hairline();
        let (known, issued, shown) = (self.view.known, self.view.issued, self.receive_shown());
        let fill = |text: &'static str| -> String {
            crate::i18n::tr(text)
                .replace("{known}", &known.to_string())
                .replace("{shown}", &shown.to_string())
                .replace("{issued}", &issued.to_string())
        };
        let which = if known == 0 {
            crate::i18n::tr("n hands out a subaddress — one per payer").to_string()
        } else if shown == 0 {
            if known == issued {
                fill("{known} handed out — ↓ for the newest")
            } else {
                fill("{known} addresses — ↓ for the newest")
            }
        } else if known == issued {
            fill("{shown} of {known} handed out")
        } else if issued == 0 {
            // Every one of them came from the chain, not from here.
            fill("{shown} of {known} addresses")
        } else {
            // Some predate this app, so the counts differ.
            fill("{shown} of {known} addresses · {issued} handed out")
        };
        form.dim(&which);
        form.hint(
            if request.as_ref().is_some_and(|u| u.contains("tx_amount=")) {
                crate::i18n::tr("n new  ·  a amount  ·  c copy link  ·  esc back")
            } else {
                crate::i18n::tr("n new  ·  a amount  ·  c copy address  ·  esc back")
            },
        );
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), text_area);
        if let Some((qa, rows)) = qr_rect.zip(rows.as_ref()).filter(|_| panel) {
            self.draw_qr(f, rows, qa);
        } else if let Some(qa) = qr_rect {
            let qa = card_pad(f, qa, crate::i18n::tr("scan"), 0);
            if self.stealth {
                f.render_widget(
                    Paragraph::new(Line::styled(crate::i18n::tr("hidden"), theme::muted())),
                    qa,
                );
            } else {
                match &rows {
                    // Half a code is worse than none: a clipped QR still
                    // looks like one and cannot be scanned. Say what is
                    // missing and what still works, so a short window is
                    // not mistaken for a broken one.
                    Some(rows) if rows.len() > qa.height as usize => {
                        let mut short = Form::new(qa);
                        short.dim(crate::i18n::tr("no room for the QR here"));
                        short.dim(&crate::trf!(
                            "{} rows tall, {} needed",
                            qa.height,
                            rows.len()
                        ));
                        short.dim(if request.is_some() {
                            crate::i18n::tr("c copies the payment link")
                        } else {
                            crate::i18n::tr("c copies the address")
                        });
                        let (lines, _) = short.finish();
                        f.render_widget(Paragraph::new(lines), qa);
                    }
                    Some(rows) => self.draw_qr(f, rows, qa),
                    None => {}
                }
            }
        }
        None
    }

    pub(super) fn draw_qr(&self, f: &mut Frame, rows: &[String], area: Rect) {
        if area.height == 0 {
            return;
        }
        // A code is a code in every palette: dark modules on white, the
        // polarity scanners expect. The white panel is also the quiet
        // zone when the code does not fill the card.
        const PAPER: Color = Color::Rgb(0xFF, 0xFF, 0xFF);
        const INK: Color = Color::Rgb(0x11, 0x12, 0x16);
        f.render_widget(Block::default().style(Style::default().bg(PAPER)), area);
        let ink = Style::default().fg(INK).bg(PAPER);
        let w = qr_width(rows);
        let x = area.x + area.width.saturating_sub(w) / 2;
        let y = area.y + area.height.saturating_sub(rows.len() as u16) / 2;
        for (i, l) in rows.iter().enumerate() {
            // Borrowed: `Span::styled` takes `Into<Cow<str>>`, so the
            // per-line `String` clone the old code paid every frame is
            // gone.
            f.render_widget(
                Paragraph::new(Line::styled(l.as_str(), ink)),
                Rect::new(x, y + i as u16, w, 1),
            );
        }
    }

    /// `≈ $12.34` for a whole-XMR amount, or nothing when no quote is on
    /// screen. Only the XMR side can be priced: a cross-rate between two
    /// other coins would need a second feed, and a guessed rate is worse
    /// than a blank.
    pub(super) fn xmr_fiat(&self, xmr: Option<f64>) -> Option<String> {
        let xmr = xmr.filter(|v| v.is_finite() && *v > 0.0)?;
        let price = self.view.xmr_price.as_ref()?;
        Some(format!("≈ {}", price.xmr_value(xmr)))
    }
}
