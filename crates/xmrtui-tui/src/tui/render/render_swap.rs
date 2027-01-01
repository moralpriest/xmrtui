use super::*;

impl App {
    pub(super) fn draw_swap(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let s = &self.swap;
        if s.history_open {
            let inner = card(f, area, "Swap history (encrypted)");
            if inner.height == 0 || inner.width == 0 {
                return None;
            }
            if s.history.is_empty() {
                let msg = if swap::swap_save_enabled() {
                    "No swaps recorded for this wallet yet."
                } else {
                    "Swap history is off (/set swap-save on to enable)."
                };
                f.render_widget(
                    Paragraph::new(Line::from(Span::styled(msg, theme::muted()))),
                    inner,
                );
                return None;
            }
            let sel = s.history_sel.min(s.history.len().saturating_sub(1));
            let visible = (inner.height as usize).saturating_sub(2).max(1);
            let start = sel.saturating_sub(visible / 2);
            let mut lines: Vec<Line> = Vec::with_capacity(visible + 2);
            lines.push(Line::from(vec![
                Span::styled("  PAIR", theme::muted()),
                Span::styled("               AMOUNT", theme::muted()),
                Span::styled("             RATE", theme::muted()),
                Span::styled("     STATUS", theme::muted()),
                Span::styled("             ID", theme::muted()),
            ]));
            for (idx, o) in s.history.iter().enumerate().skip(start).take(visible) {
                let picked = idx == sel;
                let prefix = if picked { "▸ " } else { "  " };
                let pair = format!(
                    "{}→{}",
                    o.ticker_from.to_uppercase(),
                    o.ticker_to.to_uppercase()
                );
                let amt = if self.stealth {
                    HIDDEN.to_string()
                } else {
                    format!(
                        "{} → {}",
                        crate::trim_num(o.amount_from),
                        crate::trim_num(o.amount_to)
                    )
                };
                let rate = o.rate_mode.label();
                let status = o.status.as_str();
                let row = format!(
                    "{prefix}{pair:<14} {amt:<22} {rate:<8} {status:<14} {}",
                    o.trade_id
                );
                let style = if picked {
                    theme::accent_bold()
                } else if o.status.done() {
                    theme::muted()
                } else {
                    theme::text()
                };
                lines.push(Line::from(Span::styled(row, style)));
            }
            f.render_widget(Paragraph::new(lines), inner);
            return None;
        }
        // A created swap makes the deposit card the subject: the form and
        // the quote table priced a trade that already exists, so the card
        // gets their rows instead. Tab brings the form back.
        let deposit_mode = s.trade.is_some() && self.focus.is_none();
        // Once created, the quote is stale: it was the estimate the trade
        // was made from, not a current offer.
        let n_quotes = if s.trade.is_some() {
            0
        } else {
            s.rate.as_ref().map(|r| r.quotes.len().min(6)).unwrap_or(0)
        };
        // form (pair + chain + address + amount) · quotes · trade
        let table_rows = if n_quotes > 0 { 1 + n_quotes } else { 0 };
        let mid = if s.trade.is_some() {
            0
        } else {
            1 + 1 + table_rows + 1
        };
        let inner = card(f, area, crate::i18n::t("card.swap"));
        if inner.height == 0 || inner.width == 0 {
            return None;
        }
        // Three bands, each clipped to what the card actually holds: a
        // window smaller than the form must not push the quotes, or the
        // hairline that closes them, past the bottom of the buffer.
        let form_h = if deposit_mode { 0 } else { 4.min(inner.height) };
        let mid_h = (mid as u16).min(inner.height - form_h);
        let tail_h = inner.height - form_h - mid_h;
        let rows = [
            // pair · chains · receive to · amount
            Rect::new(inner.x, inner.y, inner.width, form_h),
            Rect::new(inner.x, inner.y + form_h, inner.width, mid_h),
            Rect::new(inner.x, inner.y + form_h + mid_h, inner.width, tail_h),
        ];

        let buy_xmr = s.to.eq_ignore_ascii_case("xmr");
        // Work in progress is not an error: only a failed quote gets red.
        let msg_sev = if matches!(s.message.as_str(), "quoting…" | "creating swap…") {
            Severity::Info
        } else {
            Severity::Err
        };
        let cursor = if form_h > 0 {
            let mut form = Form::new(rows[0]);
            form.set_focus(self.focus);
            // The quote is XMR-only, so a leg is priced only when it is the
            // XMR one: `xmr → btc` prices what leaves, `btc → xmr` prices
            // each quote's payout. A fiat entry converts to XMR first
            // (`$50` at a $100 quote shows as 0.5 XMR sold), so the
            // priced leg and the quoted leg are the same number.
            let sell_is_xmr = s.from.eq_ignore_ascii_case("xmr");
            let parsed_swap = Self::parse_swap_amount_for(
                &s.amount,
                &s.from,
                self.swap_sell_price.as_ref(),
                self.view.xmr_price.as_ref(),
            );
            let sell_fiat = if sell_is_xmr {
                self.xmr_fiat(parsed_swap.as_ref().ok().copied())
            } else {
                None
            };
            form.field_pair(
                (crate::i18n::t("field.sell"), Focus::SwFrom, &s.from),
                "→  ",
                (crate::i18n::t("field.buy"), Focus::SwTo, &s.to),
            );
            // The chain each side moves on. A ticker is not an asset on its
            // own — `usdt` is on seven of them — so the pair line names the
            // ticker and this line names the network the swap will use.
            let (from_net, to_net) = (
                s.net_of(true, &self.swap_assets),
                s.net_of(false, &self.swap_assets),
            );
            let pair_hint = if self.focus == Some(Focus::SwFrom) || self.focus == Some(Focus::SwTo)
            {
                "  enter picks the asset · ↑↓ chain"
            } else {
                ""
            };
            // `btc on Bitcoin  →  xmr on Monero`: the ticker in its coin's
            // colour, the chain spelled the way a person says it, and the
            // two ends told apart at a glance — the coins leaving and the
            // chain they land on. The chain is the part that can burn a
            // transfer, so it is the word that carries the weight.
            let mut chain_row = form.lead();
            chain_row.push(form.label(crate::i18n::tr("chain")));
            for (i, (ticker, net, style)) in [
                (&s.from, &from_net, theme::accent_bold()),
                (&s.to, &to_net, theme::ok().add_modifier(Modifier::BOLD)),
            ]
            .into_iter()
            .enumerate()
            {
                if i == 1 {
                    chain_row.push(Span::styled("  →  ", theme::muted()));
                }
                let t = ticker.trim();
                if t.is_empty() {
                    chain_row.push(Span::styled("—", theme::muted()));
                    continue;
                }
                let n = network_name(net);
                // Tickers are upper case wherever they are shown: `BTC`,
                // not `btc`. A coin is an acronym, and the chain beside it
                // stays a spelled-out name (`on Bitcoin`).
                chain_row.push(Span::styled(t.to_uppercase(), asset_style(t)));
                chain_row.push(Span::styled(" on ", theme::muted()));
                chain_row.push(Span::styled(n, style));
            }
            if !pair_hint.is_empty() {
                chain_row.push(Span::styled(format!("    {pair_hint}"), theme::muted()));
            }
            // Which service a quote will be asked of, named on the line
            // that says where the money moves. Always shown: the best
            // line names a provider, but two rails can quote the same
            // pair at different prices, and a stale quote from the other
            // rail is exactly the confusion this line prevents.
            chain_row.push(Span::styled(
                format!("    via {}", s.rail.label()),
                theme::muted(),
            ));
            let rate_style = if s.rate_mode.is_fixed() {
                theme::accent_bold()
            } else {
                theme::muted()
            };
            chain_row.push(Span::styled(" · ", theme::muted()));
            chain_row.push(Span::styled(s.rate_mode.label(), rate_style));
            form.rows(chain_row);
            // An empty payout is the wallet's own address, so show which one
            // the swap will pay instead of an empty line that reads as "no
            // address". Picking a subaddress is ↑↓ on this field; ^A switches
            // the field between the name kept here and the raw address.
            let own = s.to.eq_ignore_ascii_case("xmr");
            let fallback = own && s.payout_addr.trim().is_empty();
            let focused = self.focus == Some(Focus::SwPayout);
            let payout = if fallback {
                self.shown_address()
            } else {
                s.payout_addr.clone()
            };
            let own_label = if self.stealth {
                HIDDEN.to_string()
            } else {
                self.receive_label()
            };
            let masked_payout = if self.stealth && !payout.is_empty() {
                HIDDEN.to_string()
            } else {
                payout.clone()
            };
            let (shown, style, end) = if fallback {
                let (text, toggle) = if s.show_payout_addr {
                    (masked_payout.as_str(), "^a label")
                } else {
                    (own_label.as_str(), "^a address")
                };
                let annotation = if focused {
                    format!("enter list · ↑↓ pick · {toggle}")
                } else {
                    toggle.to_string()
                };
                (text, theme::muted(), Some((annotation, theme::muted())))
            } else {
                (masked_payout.as_str(), theme::text(), None)
            };
            form.field_end_tint(
                crate::i18n::tr("receive to"),
                Focus::SwPayout,
                shown,
                false,
                style,
                end,
            );
            // The amount is the last line of the form by design: Enter is how
            // a quote is fetched, so the field a Tab walk ends on is the one
            // that submits rather than the one that opens a list.
            // Below the pair's minimum the fiat reading gives way to the
            // number that would pass: creating below it is a refusal the
            // service explains with an empty error object, so the field
            // says it before Enter is spent on one.
            let typed: f64 = parsed_swap.as_ref().copied().unwrap_or(0.0);
            // The typed amount is the deposit sent to the provider; for
            // XMR-funded swaps the 2% dev fee is added on top.
            let deposit = typed;
            let under_min = s
                .rate
                .as_ref()
                .is_some_and(|r| r.min_from > 0.0 && deposit > 0.0 && deposit < r.min_from);
            let note: Option<(String, Style)> = if self.stealth {
                None
            } else if under_min {
                let min = s.rate.as_ref().map(|r| r.min_from).unwrap_or(0.0);
                Some((
                    format!("min {} {}", crate::trim_num(min), s.from.to_uppercase()),
                    theme::err(),
                ))
            } else if price::Price::looks_fiat(s.amount.trim()) {
                // The typed fiat and the sell-coin units it becomes:
                // what was asked for, then what will actually be sold.
                match &parsed_swap {
                    Ok(units) => Some((
                        format!("= {} {}", crate::trim_num(*units), s.from.to_uppercase()),
                        theme::ok(),
                    )),
                    Err(e) => Some((format!("{}{}", theme::CROSS, e), theme::err())),
                }
            } else {
                sell_fiat.map(|f| (f, theme::muted()))
            };
            form.field_end(
                crate::i18n::t("field.sell_amount"),
                Focus::SwAmount,
                &s.amount,
                self.stealth,
                note,
            );
            let (lines, cursor) = form.finish();
            f.render_widget(Paragraph::new(lines), rows[0]);
            cursor
        } else {
            None
        };

        // Mid section, row by row: hairline · best-or-prompt · table ·
        // hairline. Built from explicit rows so the empty state and the
        // populated state share one shape, and each row is drawn only when
        // the band is tall enough to hold it.
        let mid_area = rows[1];
        let row = |y: u16, h: u16| Rect::new(mid_area.x, y, mid_area.width, h);
        if mid_area.height > 0 {
            f.render_widget(self.hairline(row(mid_area.y, 1)), row(mid_area.y, 1));
        }

        if mid_area.height > 1 {
            let mut best = Form::new(row(mid_area.y + 1, 1));
            match &s.rate {
                Some(r) => {
                    let amt_str = if self.stealth {
                        HIDDEN.to_string()
                    } else {
                        format!("{:.4}", r.amount_to)
                    };
                    let mut text = crate::trf!(
                        "best · you get {} {} via {}",
                        amt_str,
                        s.to.to_uppercase(),
                        r.provider
                    );
                    if !self.stealth {
                        if let Some(fiat) = self.xmr_fiat(buy_xmr.then_some(r.amount_to)) {
                            let _ = write!(text, "  {fiat}");
                        }
                        if s.from.eq_ignore_ascii_case("xmr") && r.amount_from > 0.0 {
                            let fee = swap::dev_fee_xmr_str(r.amount_from);
                            let _ = write!(text, "  (+ 2% dev fee: {fee} XMR)");
                        }
                    }
                    best.raw(&text, theme::ok().add_modifier(Modifier::BOLD));
                }
                None => best.dim(crate::i18n::tr("no quotes yet — [enter] to fetch")),
            }
            let (best_lines, _) = best.finish();
            f.render_widget(Paragraph::new(best_lines), row(mid_area.y + 1, 1));
        }

        if n_quotes > 0 && mid_area.height > 2 {
            // Header plus the quotes, but never more rows than the band has:
            // the table clips its own rows, the area must not leave it.
            let table_h = (1 + n_quotes as u16).min(mid_area.height - 2);
            let table_area = Rect::new(
                mid_area.x + theme::GUTTER,
                mid_area.y + 2,
                mid_area.width.saturating_sub(theme::GUTTER),
                table_h,
            );
            let widths = [
                Constraint::Length(16),
                Constraint::Length(if buy_xmr && self.view.xmr_price.is_some() {
                    30
                } else {
                    14
                }),
                Constraint::Min(6),
            ];
            let header = Row::new(vec![
                Cell::from(crate::i18n::tr("provider")),
                Cell::from(format!("{:>14}", crate::i18n::tr("you get"))),
                Cell::from(crate::i18n::tr("kyc level")),
            ])
            .style(theme::muted());
            let items: Vec<Row> = s
                .rate
                .as_ref()
                .map(|r| {
                    r.quotes
                        .iter()
                        .take(6)
                        .map(|q| {
                            let kyc_st = match q.kyc_level {
                                0 => theme::ok(),
                                1 => theme::warn(),
                                _ => theme::err(),
                            };
                            let mut got = if self.stealth {
                                format!("{HIDDEN} {}", s.to.to_uppercase())
                            } else {
                                format!("{:.4} {}", q.amount_to, s.to.to_uppercase())
                            };
                            if !self.stealth {
                                if let Some(fiat) = self.xmr_fiat(buy_xmr.then_some(q.amount_to)) {
                                    let _ = write!(got, "  {fiat}");
                                }
                            }
                            Row::new(vec![
                                Cell::from(theme::clip(&q.provider, 15)),
                                Cell::from(format!("{got:>14}")),
                                Cell::from(Span::styled(
                                    format!(
                                        "{} · {}",
                                        q.kyc_level,
                                        crate::i18n::tr_str(q.kyc_label())
                                    ),
                                    kyc_st,
                                )),
                            ])
                            .style(theme::text())
                        })
                        .collect()
                })
                .unwrap_or_default();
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
            state.select(Some(self.quote_sel.min(n_quotes - 1)));
            f.render_stateful_widget(table, table_area, &mut state);
            render_scrollbar(f, table_area, n_quotes, self.quote_sel);
        }
        // The closing rule goes on the band's last row, but only when that
        // row is not the best line already drawn.
        if mid_area.height > 2 {
            let close = row(mid_area.y + mid_area.height - 1, 1);
            f.render_widget(self.hairline(close), close);
        }

        // The deposit QR sits beside the trade, never under it: a code
        // that pushes the address off the card is worse than no code.
        // A created swap gets the whole card, so the code usually has the
        // rows it needs; when the amount-carrying URI is still too tall,
        // the bare address is the fallback — a code without the amount is
        // still a deposit a scanner can fill in.
        let tail_area = rows[2];
        // Only a live trade has a deposit to make. A closed one keeps its
        // id and address for the record, but a scannable code would point
        // a wallet at an address the trade no longer wants money at. Under
        // stealth mode, suppress the scannable QR completely so a camera
        // cannot read the deposit address or amount off screen.
        let payload = (!self.stealth)
            .then(|| {
                s.trade
                    .as_ref()
                    .filter(|t| !t.status.done())
                    .map(|t| swap::deposit_uri(&t.ticker_from, &t.deposit_addr, t.amount_from))
            })
            .flatten();
        // Both dimensions, not just the width: `qr_rows_fitted` hands back
        // the trimmed code even when it is still too tall, and drawing it
        // past the bottom of the buffer panics inside ratatui.
        let qr_fits = |rows: Vec<String>| {
            let cols = qr_width(&rows);
            (cols > 0 && tail_area.width >= cols + 24 && rows.len() <= tail_area.height as usize)
                .then_some(rows)
        };
        let qr = if self.stealth {
            None
        } else {
            payload
                .as_deref()
                .and_then(|p| qr_rows_fitted(p, tail_area.height))
                .and_then(qr_fits)
                .or_else(|| {
                    s.trade
                        .as_ref()
                        .filter(|t| !t.status.done())
                        .and_then(|t| qr_rows_quiet(t.deposit_addr.trim(), false).and_then(qr_fits))
                })
        };
        let qr_cols = qr.as_ref().map(|r| qr_width(r)).unwrap_or(0);
        let (text_area, qr_area) = if qr.is_some() {
            let c = Layout::horizontal([
                Constraint::Min(0),
                Constraint::Length(2),
                Constraint::Length(qr_cols + 2),
            ])
            .split(tail_area);
            (c[0], Some(c[2]))
        } else {
            (tail_area, None)
        };
        let mut tail = Form::new(text_area);
        // With no room for the code the trade is text-only, and on a short
        // tail the decorative rows go first: the amount, the address to pay
        // and the keys that act on it are what has to stay on screen.
        let compact = qr_area.is_none() && tail_area.height < 10;
        if let Some(t) = &s.trade {
            let done = t.status.done();
            if !compact {
                tail.blank();
            }
            if !compact || tail_area.height >= 8 {
                // The exchange is named here because it is the party that
                // holds the swap: support asks for it, and it is the one
                // thing the quote table showed that the card dropped.
                let (mark, style) = status_face(&t.status, self.born);
                let via = if t.provider.is_empty() {
                    String::new()
                } else {
                    format!(" via {}", theme::clip(&t.provider, 16))
                };
                tail.raw(
                    &format!(
                        "{} {}{} · {} {}",
                        crate::i18n::tr("trade"),
                        theme::clip(&t.trade_id, 18),
                        via,
                        mark,
                        crate::i18n::tr(t.status.label())
                    ),
                    style,
                );
            }
            // A failed refresh used to vanish: its message was only drawn
            // when no trade was on screen, which is exactly when a trade
            // is not. It sits under the status line now.
            if !s.message.is_empty() {
                tail.note(msg_sev, crate::i18n::tr_str(&s.message));
            }
            if done {
                // A closed trade is a record, not an instruction. The
                // amounts that describe a payment still to be made and
                // the memo that tells a depositor where to send it both
                // go; the address stays, dimmed, because it is what a
                // support thread asks to see.
                if matches!(t.status, swap::TradeStatus::Finished)
                    && t.amount_to > 0.0
                    && !t.ticker_to.is_empty()
                {
                    let to = if t.payout_addr.is_empty() {
                        String::new()
                    } else if self.stealth {
                        format!(" to {HIDDEN}")
                    } else {
                        format!(" to {}", theme::clip(&t.payout_addr, 24))
                    };
                    let amt = if self.stealth {
                        HIDDEN.to_string()
                    } else {
                        t.amount_to.to_string()
                    };
                    tail.kv(
                        crate::i18n::tr("received"),
                        &format!("{amt} {}{to}", t.ticker_to.to_uppercase()),
                        theme::text(),
                    );
                }
            } else {
                let send_fiat = if self.stealth {
                    None
                } else {
                    self.xmr_fiat(
                        t.ticker_from
                            .eq_ignore_ascii_case("xmr")
                            .then_some(t.amount_from),
                    )
                };
                let amt_from = if self.stealth {
                    HIDDEN.to_string()
                } else {
                    t.amount_from.to_string()
                };
                tail.kv(
                    crate::i18n::tr("send exactly"),
                    &format!(
                        "{amt_from} {}{}",
                        t.ticker_from.to_uppercase(),
                        send_fiat.map(|f| format!("  {f}")).unwrap_or_default()
                    ),
                    theme::text(),
                );
                if t.ticker_from.eq_ignore_ascii_case("xmr") && t.amount_from > 0.0 {
                    let fee_str = if self.stealth {
                        HIDDEN.to_string()
                    } else {
                        swap::dev_fee_xmr_str(t.amount_from)
                    };
                    let total_str = if self.stealth {
                        HIDDEN.to_string()
                    } else {
                        let total = t.amount_from + swap::dev_fee_xmr(t.amount_from);
                        let s = format!("{total:.12}");
                        s.trim_end_matches('0').trim_end_matches('.').to_string()
                    };
                    tail.kv(
                        "dev fee (2%)",
                        &format!("{fee_str} XMR  (total {total_str} XMR + tx fee)"),
                        theme::muted(),
                    );
                }
                // The trade parsed from CypherGoat's reply carries the
                // payout estimate too; showing it is what makes the fiat
                // suffix on this side mean something.
                let got_fiat = if self.stealth {
                    None
                } else {
                    self.xmr_fiat(
                        t.ticker_to
                            .eq_ignore_ascii_case("xmr")
                            .then_some(t.amount_to),
                    )
                };
                if t.amount_to > 0.0 && !t.ticker_to.is_empty() {
                    let amt_to = if self.stealth {
                        HIDDEN.to_string()
                    } else {
                        t.amount_to.to_string()
                    };
                    tail.kv(
                        crate::i18n::tr("you get"),
                        &format!(
                            "{amt_to} {}{}",
                            t.ticker_to.to_uppercase(),
                            got_fiat.map(|f| format!("  {f}")).unwrap_or_default()
                        ),
                        theme::text(),
                    );
                }
            }
            let deposit = self.addr(&t.deposit_addr);
            let addr_style = if done { theme::muted() } else { theme::text() };
            // The address is chunked to the card's width, not a fixed 40:
            // a wide window spends one row on it rather than three.
            let chunk_w =
                ((text_area.width as usize).saturating_sub(VALUE_X as usize)).clamp(8, 60);
            for chunk in char_chunks(&deposit, chunk_w) {
                tail.raw(&chunk, addr_style);
            }
            if !t.deposit_memo.is_empty() && !compact && !done {
                let memo = if self.stealth {
                    HIDDEN.to_string()
                } else {
                    theme::clip(&t.deposit_memo, 50)
                };
                tail.kv(crate::i18n::tr("memo"), &memo, theme::text());
            }
            if !compact {
                tail.blank();
            }
            tail.hint(if deposit_mode {
                if done {
                    crate::i18n::tr("c copy address  ·  enter re-quote  ·  tab edit  ·  esc back")
                } else {
                    crate::i18n::tr(
                        "c copy address  ·  enter refresh status  ·  tab edit  ·  esc back",
                    )
                }
            } else if t.ticker_from == "xmr" {
                crate::i18n::tr(
                    "c copy address  ·  2 send — the deposit is already filled in  ·  esc back",
                )
            } else {
                crate::i18n::tr("c copy address  ·  enter refresh status  ·  esc back")
            });
            if qr_area.is_none() && !done {
                tail.dim(crate::i18n::tr("no room for the QR here"));
            }
        } else if !s.message.is_empty() {
            tail.blank();
            tail.note(msg_sev, crate::i18n::tr_str(&s.message));
        } else {
            tail.blank();
            // What the selected row's level actually means, said in full
            // rather than left to the two-word label: no provider can
            // promise it will never ask for ID.
            if let Some(r) = &s.rate {
                if let Some(q) = r
                    .quotes
                    .get(self.quote_sel.min(r.quotes.len().saturating_sub(1)))
                {
                    let st = match q.kyc_level {
                        0 => theme::ok(),
                        1 => theme::warn(),
                        _ => theme::err(),
                    };
                    tail.wrap(
                        &format!(
                            "{} · {}",
                            q.provider,
                            crate::trf!(
                                "kyc {} {} — {}",
                                q.kyc_level,
                                crate::i18n::tr_str(q.kyc_label()),
                                crate::i18n::tr_str(q.kyc_note())
                            )
                        ),
                        st,
                    );
                }
            }
            // The level is a risk rating, not a KYC yes/no: say what it
            // means next to the table that uses it.
            if n_quotes > 0 {
                tail.dim(crate::i18n::tr("kyc level · 0 none  1 rare  2 may ask"));
            }
            // The counterparty story differs by rail, so the line under
            // the table says which one the visible quote belongs to.
            // CypherGoat is an aggregator: it takes no cut and holds no
            // funds. GhostSwap is the counterparty itself.
            match s.rail {
                swap::Rail::CypherGoat => tail.dim(crate::i18n::tr(
                    "g switch provider  ·  rates by CypherGoat — no fee of its own, no custody",
                )),
                swap::Rail::GhostSwap => tail.dim(crate::i18n::tr(
                    "g switch provider  ·  rates by GhostSwap — direct counterparty, holds the deposit during the swap",
                )),
            }
        }
        let (tail_lines, _) = tail.finish();
        f.render_widget(Paragraph::new(tail_lines), text_area);
        if let (Some(qa), Some(rows)) = (qr_area, qr.as_ref()) {
            self.draw_qr(f, rows, qa);
        }
        cursor
    }
}
