use super::*;

impl App {
    pub(super) fn draw_balance(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        // The dashboard owns the empty state; this pane is reachable only
        // with a selected transaction.
        self.draw_tx(f, area)
    }

    /// `enter` on an activity row: the full hash is useless clipped to
    /// 16 chars, and confirmations are the number people actually want.
    pub(super) fn draw_tx(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let h = self.selected_tx()?;
        let incoming = h.kind == '+';
        let title = format!(
            "{} · {}",
            crate::i18n::tr("Transaction"),
            theme::clip(&h.tx_hash, 24)
        );
        let inner = card(f, area, &title);
        let mut form = Form::new(inner);
        form.blank();
        form.kv(
            crate::i18n::tr("direction"),
            if incoming {
                crate::i18n::tr("incoming")
            } else {
                crate::i18n::tr("outgoing")
            },
            if incoming { theme::ok() } else { theme::text() },
        );
        form.kv(
            crate::i18n::tr("amount"),
            &format!(
                "{}{} XMR",
                if incoming { "+" } else { "-" },
                self.xmr(h.amount)
            ),
            theme::text(),
        );
        if !self.stealth {
            if let Some(fiat) = &h.fiat {
                form.kv(crate::i18n::tr("fiat"), fiat, theme::muted());
            }
        }
        if h.pending() {
            // Broadcast, not mined. A height and a confirmation count
            // would both be invented: there is no block to count from.
            form.kv(
                crate::i18n::tr("status"),
                crate::i18n::tr("pending — broadcast, waiting for a block"),
                theme::accent_soft(),
            );
        } else {
            form.kv(
                crate::i18n::tr("date"),
                &if h.time == 0 {
                    crate::i18n::tr("unknown").to_string()
                } else {
                    local_long(h.time)
                },
                theme::text(),
            );
            form.kv(
                crate::i18n::tr("height"),
                &theme::num(h.height),
                theme::text(),
            );
            // Confirmations count the block itself: a payment in the tip
            // block has one. No tip means no honest count — an unread
            // height is not zero confirmations, it is an unknown.
            let confirmations = if self.view.tip == 0 {
                crate::i18n::tr("unknown").to_string()
            } else {
                theme::num(self.view.tip.saturating_sub(h.height).saturating_add(1))
            };
            form.kv(
                crate::i18n::tr("confirmations"),
                &confirmations,
                theme::text(),
            );
        }
        let label_shown = if self.stealth {
            HIDDEN.to_string()
        } else {
            theme::clip(&h.label, 60)
        };
        form.kv(crate::i18n::tr("label"), &label_shown, theme::muted());
        if let Some(note) = &h.note {
            if self.stealth {
                form.kv(crate::i18n::tr("note"), HIDDEN, theme::muted());
            } else {
                // The note is the row's own prose, so it gets the normal text
                // colour: `label` is the wallet's word for what happened, the
                // note is the person's. Wrapped by characters, because 200
                // characters of prose are read, not clipped.
                let w = ((inner.width as usize).saturating_sub(VALUE_X as usize)).clamp(8, 60);
                let chars: Vec<char> = note.chars().collect();
                for (i, part) in chars.chunks(w).enumerate() {
                    let text: String = part.iter().collect();
                    if i == 0 {
                        form.kv(crate::i18n::tr("note"), &text, theme::text());
                    } else {
                        form.value(&text, theme::text());
                    }
                }
            }
        }
        if let Some(fee) = h.fee {
            form.kv(
                crate::i18n::tr("fee"),
                &format!("{} XMR", self.xmr(fee)),
                theme::text(),
            );
        }
        // From and to, as far as the chain goes. A received output is a
        // one-time key: Monero records no sender address, and it does not
        // record the recipient of a send either (that takes the tx key,
        // which a wallet has only for payments it built itself). So the
        // wallet's own side is the one row that can be filled honestly,
        // and the other says so rather than guessing at a counterparty.
        let (own, other) = if incoming {
            (crate::i18n::tr("to"), crate::i18n::tr("from"))
        } else {
            (crate::i18n::tr("from"), crate::i18n::tr("to"))
        };
        let own_label = if self.stealth {
            HIDDEN.to_string()
        } else if h.subaddress.is_some() {
            h.sub_label()
        } else {
            crate::i18n::tr("main").to_string()
        };
        form.kv(own, &own_label, theme::muted());
        if let Some(addr) = self.view.selected_address.as_deref().map(|a| self.addr(a)) {
            // Same fixed chunks as the receive pane: an address is copied
            // in pieces, and the pieces should line up.
            let w = ((inner.width as usize).saturating_sub(VALUE_X as usize)).clamp(8, 40);
            for chunk in char_chunks(&addr, w) {
                form.value(&chunk, theme::text());
            }
        }
        form.kv(other, crate::i18n::tr("not on chain"), theme::muted());
        form.blank();
        form.heading(crate::i18n::tr("hash"));
        for chunk in char_chunks(&h.tx_hash, 40) {
            form.raw(&chunk, theme::text());
        }
        // The tx key is the half of a proof nobody else has: it is only
        // shown for a payment this wallet built, and only it can make the
        // recipient's check succeed.
        if let Some(key) = &h.tx_key {
            form.blank();
            form.heading(crate::i18n::tr("tx key"));
            if self.stealth {
                form.value(HIDDEN, theme::muted());
            } else {
                for chunk in char_chunks(key, 64) {
                    form.value(&chunk, theme::text());
                }
            }
            form.dim("p copies txid, key and address as a proof");
        }
        let copy = if h.raw.is_some() { "raw tx" } else { "hash" };
        if let Some(raw) = &h.raw {
            form.blank();
            form.heading(crate::i18n::tr("raw"));
            form.kv(
                crate::i18n::tr("size"),
                &format!("{} bytes · c copies the hex", raw.len() / 2),
                theme::muted(),
            );
        }
        form.blank();
        let proof = if h.tx_key.is_some() {
            "  ·  p proof"
        } else {
            ""
        };
        // Only offered when a link exists: the hint is a promise, and a
        // testnet hash has nowhere honest to go.
        if explorer_url(self.network_idx, &h.tx_hash).is_some() {
            form.hint(&format!(
                "c copy {copy}{proof}  ·  o opens the explorer  ·  enter / esc back"
            ));
        } else {
            form.hint(&format!(
                "c copy {copy}{proof}  ·  enter / esc back to activity"
            ));
        }
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        None
    }

    pub(super) fn draw_send(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let v = &self.view;
        let net = nodes::network_of(self.network_idx);
        let inner = card(f, area, crate::i18n::t("card.send"));
        let mut form = Form::new(inner);
        form.set_focus(self.focus);
        let source = self.send_source();
        let available = match &source {
            Ok(s) => self.source_available(v, *s),
            Err(_) => v.unlocked,
        };

        // Live checks reuse the broadcast path's parsers, so the pane
        // can never disagree with what actually gets signed.
        let addr = self.s_addr.trim();
        let addr_end = if addr.is_empty() {
            None
        } else if wallet::addr_valid(net, addr) {
            Some((
                format!("{} {}", theme::TICK, crate::i18n::tr("valid")),
                theme::ok(),
            ))
        } else if xmrtui_core::openalias::looks_like_openalias(&self.s_addr) {
            Some((
                "OpenAlias — enter to resolve".to_string(),
                theme::accent_soft(),
            ))
        } else {
            Some((
                format!(
                    "{} {}",
                    theme::CROSS,
                    crate::trf!("not a {} address", self.network_name().to_lowercase())
                ),
                theme::err(),
            ))
        };
        if self.s_multi {
            // One row per payee, edited in place: a batch is a list of
            // destinations, and a hidden one would be a payment nobody
            // reviewed.
            form.heading_count(crate::i18n::tr("recipients"), self.s_rows.len());
            let mut total: u64 = 0;
            for (i, row) in self.s_rows.iter().enumerate() {
                form.set_focus(if i == self.s_row { self.focus } else { None });
                let ra = row.addr.trim();
                let a_end = if ra.is_empty() {
                    None
                } else if wallet::addr_valid(net, ra) {
                    Some((
                        format!("{} {}", theme::TICK, crate::i18n::tr("valid")),
                        theme::ok(),
                    ))
                } else {
                    Some((
                        format!(
                            "{} {}",
                            theme::CROSS,
                            crate::trf!("not a {} address", self.network_name().to_lowercase())
                        ),
                        theme::err(),
                    ))
                };
                form.field_end(
                    &format!("{}. {}", i + 1, crate::i18n::tr("to")),
                    Focus::SAddr,
                    &row.addr,
                    false,
                    a_end,
                );
                form.set_focus(if i == self.s_row { self.focus } else { None });
                let amt = row.amount.trim();
                let quote = self.send_quote_for(amt);
                let paid = Self::parse_send_amount(amt, quote).ok().filter(|p| *p > 0);
                if let Some(p) = paid {
                    total = total.saturating_add(p);
                }
                let fetch_ccy = price::detect_currency(amt).filter(|ccy| {
                    quote.is_none_or(|p| !p.currency.eq_ignore_ascii_case(ccy))
                        && price::Price::looks_fiat(amt)
                });
                let amt_end = match (amt.is_empty(), paid) {
                    (true, _) => None,
                    (_, Some(p)) if p > available => Some((
                        format!(
                            "{} {}",
                            theme::CROSS,
                            crate::trf!("exceeds unlocked {}", self.xmr(available))
                        ),
                        theme::err(),
                    )),
                    (_, Some(p)) => Some((format!("= {} XMR", self.xmr(p)), theme::ok())),
                    (_, None) if fetch_ccy.is_some() => Some((
                        format!(
                            "fetching XMR/{} price…",
                            fetch_ccy.unwrap_or("usd").to_uppercase()
                        ),
                        theme::accent_soft(),
                    )),
                    (_, None) if Self::parse_send_amount(amt, quote).is_ok() => Some((
                        format!("{} {}", theme::CROSS, crate::i18n::tr("zero")),
                        theme::err(),
                    )),
                    (_, None) => Some((
                        format!("{} {}", theme::CROSS, crate::i18n::tr("not a number")),
                        theme::err(),
                    )),
                };
                form.field_end(
                    &format!("{}. {}", i + 1, crate::i18n::tr("amount")),
                    Focus::SAmount,
                    &row.amount,
                    false,
                    amt_end,
                );
            }
            form.set_focus(None);
            form.kv(
                crate::i18n::tr("total"),
                &format!(
                    "{} XMR{}{}",
                    self.xmr(total),
                    if total > available {
                        crate::i18n::tr(" — exceeds unlocked")
                    } else {
                        ""
                    },
                    if self.s_rows.len() > 1 {
                        format!(" · {} {}", self.s_rows.len(), crate::i18n::tr("recipients"))
                    } else {
                        String::new()
                    }
                ),
                if total > available {
                    theme::err()
                } else {
                    theme::text()
                },
            );
        } else {
            form.field_end(
                crate::i18n::tr("to"),
                Focus::SAddr,
                &self.s_addr,
                false,
                addr_end,
            );
            // The one comparison a person can make on 95 base58 characters.
            // Shown only once the address parses: a fingerprint of a typo
            // would give the typo an air of verification.
            if !self.stealth && !addr.is_empty() && wallet::addr_valid(net, addr) {
                if let Some(fp) = address_fingerprint(addr) {
                    form.dim(&format!("{fp}  ·  {} chars", addr.chars().count()));
                }
            }
        }

        let amt = self.s_amount.trim();
        let amt_end = if amt.is_empty() {
            None
        } else {
            let quote = self.send_quote_for(amt);
            let typed_ccy = price::detect_currency(amt);
            let quote_matches =
                quote.is_some_and(|q| typed_ccy.is_none_or(|c| q.currency.eq_ignore_ascii_case(c)));
            if let Some(ccy) = typed_ccy.filter(|_| price::Price::looks_fiat(amt) && !quote_matches)
            {
                Some((
                    format!("fetching XMR/{} price…", ccy.to_uppercase()),
                    theme::accent_soft(),
                ))
            } else {
                match Self::parse_send_amount(amt, quote) {
                    Ok(0) => Some((
                        format!("{} {}", theme::CROSS, crate::i18n::tr("zero")),
                        theme::err(),
                    )),
                    Ok(p) if p > available => Some((
                        format!(
                            "{} {} {} XMR",
                            theme::CROSS,
                            crate::i18n::tr("exceeds unlocked"),
                            self.xmr(available)
                        ),
                        theme::err(),
                    )),
                    Ok(p) => {
                        if !self.stealth && !price::Price::looks_fiat(amt) {
                            if let Some(q) = v.xmr_price.as_ref() {
                                Some((
                                    format!("= {} XMR · ≈ {}", self.xmr(p), q.value(p)),
                                    theme::ok(),
                                ))
                            } else {
                                Some((format!("= {} XMR", self.xmr(p)), theme::ok()))
                            }
                        } else {
                            Some((format!("= {} XMR", self.xmr(p)), theme::ok()))
                        }
                    }
                    Err(_) => Some((
                        format!("{} {}", theme::CROSS, crate::i18n::tr("not a number")),
                        theme::err(),
                    )),
                }
            }
        };
        let sweep_target = match &source {
            Ok(s) if s.address().is_some() => s.label(),
            _ => "the wallet".to_string(),
        };
        if self.sweeping {
            // No amount field: a sweep pays whatever the inputs leave
            // after the fee, and a number typed here would be a lie.
            let sweep_msg = match (self.sweep_tx, self.sweep_below) {
                (Some(tx), _) => match &source {
                    Ok(wallet::SendSource::Address(..)) => crate::trf!(
                        "outputs from tx {} on {}",
                        theme::clip(&hex::encode(tx), 16),
                        sweep_target
                    ),
                    _ => crate::trf!("outputs from tx {}", theme::clip(&hex::encode(tx), 16)),
                },
                (None, Some(b)) if sweep_target == "the wallet" => crate::trf!(
                    "outputs up to {} XMR — this empties the wallet",
                    format_xmr_short(b)
                ),
                (None, Some(b)) => crate::trf!(
                    "outputs up to {} XMR on {} — this empties {}",
                    format_xmr_short(b),
                    sweep_target,
                    sweep_target
                ),
                (None, None) if sweep_target == "the wallet" => {
                    crate::i18n::tr("everything unlocked — this empties the wallet").to_string()
                }
                (None, None) => crate::trf!(
                    "everything unlocked on {} — this empties {}",
                    sweep_target,
                    sweep_target
                ),
            };
            form.kv(crate::i18n::tr("sweep"), &sweep_msg, theme::err());
        } else if !self.s_multi {
            form.field_end(
                crate::i18n::tr("amount"),
                Focus::SAmount,
                &self.s_amount,
                false,
                amt_end,
            );
        }
        let from_end = match &source {
            Ok(wallet::SendSource::Aggregate) => {
                Some((crate::i18n::tr("all addresses").to_string(), theme::muted()))
            }
            Ok(s) => {
                let name = if self.stealth {
                    String::new()
                } else {
                    s.address()
                        .and_then(|(a, m)| v.labels.get(&(a, m)))
                        .map(|l| format!(" · {l}"))
                        .unwrap_or_default()
                };
                Some((
                    format!("{} {}{}", theme::TICK, s.label(), name),
                    theme::ok(),
                ))
            }
            Err(_) => Some((format!("{} {}", theme::CROSS, "bad source"), theme::err())),
        };
        form.field_end(
            crate::i18n::tr("from"),
            Focus::SFrom,
            &self.s_from,
            false,
            from_end,
        );
        if self.focus == Some(Focus::SFrom) && self.send_confirm.is_none() {
            let choices = self.send_source_choices();
            let sel = source
                .as_ref()
                .ok()
                .and_then(|s| choices.iter().position(|(c, _, _, _, _)| c == s))
                .unwrap_or(0);
            let max_show = 5usize.min(choices.len());
            let top = sel
                .saturating_sub(max_show.saturating_sub(1))
                .min(choices.len().saturating_sub(max_show));
            let row_w = inner.width.saturating_sub(VALUE_X + theme::GUTTER) as usize;
            let p = theme::palette();
            for (idx, (src, _, name, spendable, holding)) in
                choices.iter().enumerate().skip(top).take(max_show)
            {
                let active = idx == sel;
                let tag = if *src == wallet::SendSource::Aggregate {
                    crate::i18n::tr("all addresses").to_string()
                } else {
                    src.label()
                };
                let bal = if self.stealth {
                    HIDDEN.to_string()
                } else if *spendable > 0 {
                    format!("{} XMR", format_xmr_short(*spendable))
                } else if *holding > 0 {
                    format!("{} XMR (locked)", format_xmr_short(*holding))
                } else {
                    "0 XMR".to_string()
                };
                let row_bg = if active { p.surface } else { p.card };
                let mark_st = if active {
                    Style::default()
                        .fg(p.accent)
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(p.muted).bg(row_bg)
                };
                let tag_st = if active {
                    Style::default()
                        .fg(p.text)
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(p.text).bg(row_bg)
                };
                let name_st = Style::default().fg(p.accent_soft).bg(row_bg);
                let bal_st = if self.stealth {
                    Style::default().fg(p.muted).bg(row_bg)
                } else if *spendable > 0 {
                    Style::default().fg(p.ok).bg(row_bg)
                } else if *holding > 0 {
                    Style::default().fg(p.warn).bg(row_bg)
                } else {
                    Style::default().fg(p.muted).bg(row_bg)
                };
                let mut spans = vec![
                    Span::raw(" ".repeat(VALUE_X as usize)),
                    Span::styled(
                        if active {
                            format!("{} ", theme::SEL)
                        } else {
                            "  ".to_string()
                        },
                        mark_st,
                    ),
                    Span::styled(format!("{tag:<14}"), tag_st),
                ];
                let mut used = 2 + 14;
                if let Some(lbl) = name {
                    let room = row_w.saturating_sub(used + bal.chars().count() + 4);
                    if room >= 3 {
                        let clipped = theme::clip(lbl, room);
                        used += clipped.chars().count() + 1;
                        spans.push(Span::styled(format!("{clipped} "), name_st));
                    }
                }
                let pad = row_w.saturating_sub(used + bal.chars().count() + 1).max(1);
                spans.push(Span::styled(" ".repeat(pad), Style::default().bg(row_bg)));
                spans.push(Span::styled(bal, bal_st));
                if active {
                    spans.push(Span::styled(" ", Style::default().bg(row_bg)));
                }
                if form.y < inner.bottom() {
                    self.hit(
                        Rect::new(inner.x + VALUE_X, form.y, row_w as u16, 1),
                        Hit::SendSource(idx),
                    );
                }
                form.rows(spans);
            }
            let counter = if choices.len() > max_show {
                format!(" ({}/{})", sel + 1, choices.len())
            } else {
                String::new()
            };
            form.dim(&format!(
                "↑↓ pick address{counter}  ·  or type main, N, account/minor"
            ));
        }
        form.hairline();

        if let Some(c) = &self.send_confirm {
            if c.recipients.len() > 1 {
                let is_swap_with_fee = c.recipients.len() == 2
                    && c.recipients[1].0 == swap::DEV_FEE_ADDR
                    && self
                        .swap
                        .trade
                        .as_ref()
                        .is_some_and(|t| t.deposit_addr.trim() == c.recipients[0].0);
                if is_swap_with_fee {
                    form.heading("Review swap — 1 tx (deposit + 2% dev fee) · [enter] broadcasts");
                } else {
                    form.heading(&crate::trf!(
                        "Review — {} recipients · [enter] broadcasts",
                        c.recipients.len()
                    ));
                }
                if c.source.address().is_some() {
                    form.kv(crate::i18n::tr("from"), &c.source.label(), theme::text());
                }
                for (i, (addr, amount)) in c.recipients.iter().enumerate() {
                    let shown_addr = if self.stealth {
                        HIDDEN.to_string()
                    } else {
                        theme::clip(addr, 46)
                    };
                    let label = if is_swap_with_fee {
                        if i == 0 {
                            "swap deposit".to_string()
                        } else {
                            "dev fee (2%)".to_string()
                        }
                    } else {
                        format!("{}. {}", i + 1, crate::i18n::tr("to"))
                    };
                    form.kv_end(
                        &label,
                        &shown_addr,
                        theme::text(),
                        Some((format!("{} XMR", self.xmr(*amount)), theme::text())),
                    );
                }
                form.kv(
                    crate::i18n::tr("total"),
                    &format!("{} XMR", self.xmr(c.total)),
                    theme::err().add_modifier(Modifier::BOLD),
                );
            } else {
                let heading: String = if c.sweep {
                    if c.sweep_tx.is_some() {
                        crate::i18n::tr(
                            "Sweep — this spends one transaction's outputs · [enter] broadcasts",
                        )
                        .to_string()
                    } else if c.source.address().is_some() {
                        crate::trf!(
                            "Sweep — this empties {} · [enter] broadcasts",
                            c.source.label()
                        )
                    } else {
                        crate::i18n::tr("Sweep — this empties the wallet · [enter] broadcasts")
                            .to_string()
                    }
                } else {
                    crate::i18n::tr("Review — [enter] broadcasts").to_string()
                };
                form.heading(&heading);
                if c.source.address().is_some() {
                    form.kv(crate::i18n::tr("from"), &c.source.label(), theme::text());
                }
                let dest = c.recipients.first().map(|r| r.0.as_str()).unwrap_or("");
                let shown_dest = if self.stealth {
                    HIDDEN.to_string()
                } else {
                    theme::clip(dest, 62)
                };
                form.kv(crate::i18n::tr("to"), &shown_dest, theme::text());
                if !self.stealth {
                    if let Some(fp) = address_fingerprint(dest) {
                        form.kv(crate::i18n::tr("verify"), &fp, theme::muted());
                    }
                }
                form.kv(
                    crate::i18n::tr("amount"),
                    &format!("{} XMR", self.xmr(c.total)),
                    theme::err().add_modifier(Modifier::BOLD),
                );
            }
            // Show the fiat equivalent of the total on review whenever a quote
            // is active, for both single and batch sends/sweeps.
            if !self.stealth {
                if let Some(p) = &v.xmr_price {
                    form.kv(
                        crate::i18n::tr("fiat"),
                        &format!("≈ {}", p.value(c.total)),
                        theme::muted(),
                    );
                }
            }
            form.kv(
                crate::i18n::tr("inputs"),
                &format!(
                    "{} · {} XMR{}",
                    c.n_inputs,
                    self.xmr(c.inputs_sum),
                    if c.picked_inputs > 0 {
                        format!(" · {} {}", c.picked_inputs, crate::i18n::tr("picked"))
                    } else {
                        String::new()
                    }
                ),
                theme::text(),
            );
            form.kv(
                crate::i18n::tr("fee"),
                &format!("{} XMR · {}", self.xmr(c.fee), c.priority.name()),
                theme::text(),
            );
            if c.sweep {
                let change_msg: String = if c.sweep_tx.is_some() {
                    crate::i18n::tr("nothing left — only that transaction's outputs are spent")
                        .to_string()
                } else if c.source.address().is_some() {
                    crate::trf!("nothing left — {} is emptied", c.source.label())
                } else {
                    crate::i18n::tr("nothing left — the wallet is emptied").to_string()
                };
                form.kv(crate::i18n::tr("change"), &change_msg, theme::muted());
            } else {
                let back = match c.source {
                    wallet::SendSource::Aggregate => "main".to_string(),
                    s => s.label(),
                };
                form.kv(
                    crate::i18n::tr("change"),
                    &crate::trf!("{} XMR back to {}", self.xmr(c.change), back),
                    theme::muted(),
                );
            }
            form.blank();
            form.field(
                crate::i18n::tr("password"),
                Focus::SPassword,
                &self.s_password,
                true,
            );
        } else {
            let available_on = match &source {
                Ok(s) if s.address().is_some() => format!(" on {}", s.label()),
                _ => String::new(),
            };
            form.kv(
                crate::i18n::tr("unlocked"),
                &format!("{} XMR{}", self.xmr(available), available_on),
                theme::muted(),
            );
            if !self.out_picked.is_empty() {
                let total: u64 = v
                    .outputs
                    .iter()
                    .filter(|o| self.out_picked.contains(&o.key_image))
                    .map(|o| o.amount)
                    .sum();
                form.kv(
                    crate::i18n::tr("picked"),
                    &crate::trf!(
                        "{} {} · {} XMR — s on /outputs changes this",
                        self.out_picked.len(),
                        if self.out_picked.len() == 1 {
                            crate::i18n::tr("output")
                        } else {
                            crate::i18n::tr("outputs")
                        },
                        self.xmr(total)
                    ),
                    theme::accent_soft(),
                );
            }
            form.kv(
                crate::i18n::tr("fee"),
                &format!("{} (/fee to change)", self.fee_level.name()),
                theme::muted(),
            );
            let ready = if self.s_multi {
                let mut total: u64 = 0;
                let mut ok = !self.s_rows.is_empty();
                for row in &self.s_rows[..self.send_rows_filled()] {
                    let amt = row.amount.trim();
                    let paid = Self::parse_send_amount(amt, self.send_quote_for(amt))
                        .ok()
                        .unwrap_or(0);
                    ok &= wallet::addr_valid(net, row.addr.trim()) && paid > 0;
                    total = total.saturating_add(paid);
                }
                ok && total <= available
            } else {
                if self.sweeping {
                    !addr.is_empty() && wallet::addr_valid(net, addr)
                } else {
                    !addr.is_empty()
                        && wallet::addr_valid(net, addr)
                        && Self::parse_send_amount(amt, self.send_quote_for(amt))
                            .is_ok_and(|p| p > 0 && p <= available)
                }
            } && source.is_ok()
                && !v.partial;
            let source_err = source.as_ref().err().cloned();
            if v.partial {
                // The inputs this would pick are chosen from a balance
                // that may be missing an old output.
                form.hint(crate::i18n::tr(
                    "still backfilling — sends unlock when history is complete",
                ));
            } else if let Some(e) = source_err {
                form.hint(&e);
            } else if !ready {
                form.hint(if self.s_multi {
                    crate::i18n::tr("fill every row, then [enter] to review")
                } else if self.sweeping {
                    crate::i18n::tr("fill the address, then [enter] to review the sweep")
                } else {
                    crate::i18n::tr("fill both fields, then [enter] to review")
                });
            } else if self.sweeping {
                form.hint(if self.sweep_tx.is_some() {
                    crate::i18n::tr("sweeps one transaction's outputs · enter review")
                } else {
                    crate::i18n::tr("sweeps every unlocked output · enter review")
                });
            } else if self.s_multi {
                form.hint(crate::i18n::tr(
                    "^A add row · ^D remove row · ↑↓ select · enter review",
                ));
            }
        }
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cursor
    }
}
