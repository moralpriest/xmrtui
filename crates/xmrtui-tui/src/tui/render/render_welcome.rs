use super::*;

impl App {
    /// Once a wallet is open the screen shows *their* money — a hero
    /// balance over the address and the activity, not a menu of features.
    /// Locked, it is a single centered card holding the mark.
    pub(super) fn draw_welcome(&self, f: &mut Frame, area: Rect) {
        if !self.unlocked {
            self.draw_locked(f, area);
            return;
        }
        let v = &self.view;
        let hero_h = if v.partial { 8 } else { 7 }.min(area.height);
        let rows = Layout::vertical([
            Constraint::Length(hero_h),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(area);
        self.draw_hero(f, rows[0]);
        if rows[2].height < 3 {
            return;
        }
        // Wide terminals read the address and the activity side by side;
        // narrower ones (including 80-column windows, where side-by-side
        // would squeeze the activity card below the 56-col threshold and drop
        // its fiat column) stack them so every column survives.
        if area.width >= 90 {
            let side = (area.width / 3).clamp(30, 44);
            let cols = Layout::horizontal([
                Constraint::Length(side),
                Constraint::Length(2),
                Constraint::Min(0),
            ])
            .split(rows[2]);
            self.draw_address_card(f, cols[0]);
            self.draw_activity_card(f, cols[2]);
        } else {
            let address_h = 6.min(rows[2].height.saturating_sub(3));
            let stack = Layout::vertical([Constraint::Length(address_h), Constraint::Min(0)])
                .split(rows[2]);
            if address_h > 0 {
                self.draw_address_card(f, stack[0]);
            }
            self.draw_activity_card(f, stack[1]);
        }
    }

    pub(super) fn draw_locked(&self, f: &mut Frame, area: Rect) {
        let w = area.width.saturating_sub(2).min(72);
        let max_h = area.height.saturating_sub(2).min(22);
        // The logo only stays when the list below it fits too: a mark
        // that pushes the one thing the screen is for off the card is
        // decoration, not identity.
        let show_logo = max_h >= LOGO_SM_H + 6 && w >= LOGO_SM_W + 2;
        let logo_h = if show_logo { LOGO_SM_H } else { 0 };
        // The mark, a gap, the tagline and its hint, a gap, then the
        // shelf. Without the gaps the four lines read as one paragraph
        // pressed against the artwork. A single wallet needs no count
        // heading: the one name is the whole list.
        let gap_after_logo = if show_logo { 1 } else { 0 };
        let shelf_head = u16::from(self.wallet_files.len() > 1);
        // The node line sits between the tagline and the shelf: where the
        // app is pointed is part of what this screen is, not a footer
        // note. It is dropped on a card too short to hold it beside a
        // wallet: the shelf is the thing the screen is for.
        let node_h = u16::from(max_h >= 9);
        // The block — mark, tagline, node, shelf — is centered as one, the
        // way the tagline alone was: a card with everything pushed to the
        // top reads as content that failed to load.
        let mut rows = self.wallet_files.len() as u16;
        if rows > 0 {
            // Heading plus names, and the mark must still fit.
            rows =
                rows.min(max_h.saturating_sub(logo_h + gap_after_logo + 3 + node_h + shelf_head));
        }
        let content =
            logo_h + gap_after_logo + 2 + node_h + if rows > 0 { 1 + shelf_head + rows } else { 0 };
        // A card taller than its content is a frame around a hole: fit it
        // to the block, with one row of air above and below.
        let h = (content + 4).min(max_h);
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card_with_version(
            f,
            card_area,
            "xmrtui",
            concat!("v", env!("CARGO_PKG_VERSION")),
        );
        let pad = inner.height.saturating_sub(content) / 2;
        let mut y = inner.y + pad;
        if show_logo {
            let mark_w = LOGO_SM_W.min(inner.width);
            self.draw_mark(
                f,
                Rect::new(
                    inner.x + inner.width.saturating_sub(mark_w) / 2,
                    y,
                    mark_w,
                    LOGO_SM_H,
                ),
                false,
            );
            y += LOGO_SM_H + gap_after_logo;
        }
        if y < inner.bottom() {
            let lines = vec![
                Line::from(Span::styled(
                    crate::i18n::tr("your keys, your coins"),
                    theme::accent_bold(),
                )),
                Line::from(Span::styled(
                    if self.wallet_files.is_empty() {
                        crate::i18n::tr("type / to create, restore or open a wallet")
                    } else {
                        crate::i18n::tr("pick a wallet, or type / for everything else")
                    },
                    theme::muted(),
                )),
            ];
            f.render_widget(
                Paragraph::new(lines).alignment(Alignment::Center),
                Rect::new(inner.x, y, inner.width, 2.min(inner.bottom() - y)),
            );
            y += 2;
        }
        if node_h > 0 && y < inner.bottom() {
            self.draw_welcome_node(f, inner, y);
            y += 1;
        }
        if rows > 0 {
            y += 1;
        }
        self.draw_welcome_wallets(f, inner, y, rows as usize);
    }

    /// Where the app is pointed, under the tagline: the node's label, one
    /// word for its state and the tip when it has one. Muted enough to sit
    /// below the shelf in the reading order, coloured enough to be read at
    /// a glance. The whole row is the door to `/nodes`.
    pub(super) fn draw_welcome_node(&self, f: &mut Frame, inner: Rect, y: u16) {
        let d = &self.daemon;
        let mut spans = Vec::new();
        if d.url.is_empty() {
            spans.push(Span::styled("○ ", theme::muted()));
            spans.push(Span::styled(
                format!("{} · {}", crate::i18n::tr("no node"), self.network_name()),
                theme::muted(),
            ));
        } else {
            let (state, st) = self.node_state();
            let glyph = match state {
                "offline" => "✗ ",
                "connected" | "synced" => "● ",
                _ => "◌ ",
            };
            let height = if d.height > 0 {
                format!(" · {}", theme::num(d.height))
            } else {
                String::new()
            };
            let (probe, probe_st) = match self.node_probe() {
                Some((text, style)) => (format!(" · {text}"), style),
                None => (String::new(), theme::muted()),
            };
            // The name gives way, not the state, the probe or the
            // command hint.
            let fixed = glyph.chars().count()
                + 3
                + state.chars().count()
                + probe.chars().count()
                + height.chars().count()
                + " · /nodes".chars().count();
            let room = (inner.width as usize).saturating_sub(fixed).max(4);
            spans.push(Span::styled(glyph, st));
            spans.push(Span::styled(
                theme::clip(&self.node_label(), room),
                theme::text(),
            ));
            spans.push(Span::styled(" · ", theme::rule()));
            spans.push(Span::styled(state.to_string(), st));
            spans.push(Span::styled(probe, probe_st));
            spans.push(Span::styled(height, theme::muted()));
        }
        // The command makes the row findable without a pointer.
        spans.push(Span::styled(" · /nodes", theme::muted()));
        f.render_widget(
            Paragraph::new(Line::from(spans)).alignment(Alignment::Center),
            Rect::new(inner.x, y, inner.width, 1),
        );
        self.hit(Rect::new(inner.x, y, inner.width, 1), Hit::NodeList);
    }

    /// The wallet shelf on the lock screen: the files that exist, with
    /// the highlight Enter opens. It is the same list `/open` fills, so
    /// picking either way shows the same password form.
    pub(super) fn draw_welcome_wallets(&self, f: &mut Frame, inner: Rect, y: u16, shown: usize) {
        if shown == 0 || y >= inner.bottom() {
            return;
        }
        let n = self.wallet_files.len();
        // One wallet is the list; two or more are worth counting.
        let head_h = u16::from(n > 1);
        let room = (inner.bottom() - y).min(head_h + shown as u16);
        let sel = self.wallet_sel.min(n - 1);
        let start = sel.saturating_sub(shown - 1).min(n.saturating_sub(shown));
        // The shelf is a block, not a list pinned to the left edge: under a
        // centered mark and tagline, a left-aligned list reads as a
        // rendering bug. Its `►` column and names share one centered width.
        let room_for_name = inner.width.saturating_sub(3) as usize;
        let name_w = self
            .wallet_files
            .iter()
            .skip(start)
            .take(shown)
            .map(|name| name.chars().count().min(room_for_name))
            .max()
            .unwrap_or(0);
        let head = format!("{}  {n}", crate::i18n::tr("wallets"));
        let block_w = (2 + name_w).max(head.chars().count()) as u16;
        let block_w = block_w.min(inner.width);
        let mut lines = Vec::new();
        if n > 1 {
            lines.push(Line::from(vec![
                Span::styled(crate::i18n::tr("wallets"), theme::muted()),
                Span::styled(format!("  {n}"), theme::muted()),
            ]));
        }
        for (i, name) in self.wallet_files.iter().skip(start).take(shown).enumerate() {
            let active = start + i == sel;
            lines.push(Line::from(vec![
                Span::styled(
                    if active {
                        theme::SEL.to_string()
                    } else {
                        " ".to_string()
                    },
                    theme::accent_bold(),
                ),
                Span::raw(" "),
                Span::styled(
                    theme::clip(name, inner.width.saturating_sub(3) as usize),
                    if active {
                        theme::accent_bold()
                    } else {
                        theme::text()
                    },
                ),
            ]));
        }
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(
                inner.x + inner.width.saturating_sub(block_w) / 2,
                y,
                block_w,
                room,
            ),
        );
    }

    /// The one number the screen exists for: centered, gradient-lit, with
    /// the unlocked/environment line underneath.
    pub(super) fn draw_hero(&self, f: &mut Frame, area: Rect) {
        let v = &self.view;
        let alert = self.paid_flash();
        // The border joins the blink, so a payment is visible from the
        // corner of the eye even when the amount itself is not where
        // someone is looking.
        let border = match alert {
            Some((_, true)) => theme::ok(),
            _ => theme::border(),
        };
        let card_title = if v.active_account > 0 {
            match v.account_label.as_deref() {
                Some(l) => format!(
                    "{} · #{} {l}",
                    crate::i18n::t("card.wallet"),
                    v.active_account
                ),
                None => format!("{} · #{}", crate::i18n::t("card.wallet"), v.active_account),
            }
        } else {
            crate::i18n::t("card.wallet").to_string()
        };
        let inner = card_border(f, area, &card_title, border);
        let mut lines = vec![
            Line::from(Span::styled(
                crate::i18n::t("hero.available"),
                theme::muted(),
            )),
            Line::from(balance_spans(&self.xmr(v.balance))),
        ];
        // The worth line goes entirely under stealth rather than turning
        // into `≈ ••••`: a masked fiat figure is still a claim about how
        // much is there, and the XMR line above already says "hidden".
        if let Some(worth) = v.fiat_balance.as_ref().filter(|_| !self.stealth) {
            lines.push(Line::from(Span::styled(worth.clone(), theme::muted())));
        }
        let xmr_text = format!("{} XMR", self.xmr(v.unlocked));
        // "Up to date" is a claim about the chain, not about a wallet
        // being open: without a daemon or a tip there is nothing to be
        // current with, and while blocks remain the wallet is behind.
        let (status, style) = if self.daemon.url.is_empty() {
            (crate::i18n::t("status.no_daemon"), theme::muted())
        } else if self.daemon.status == ConnStatus::Failed {
            (crate::i18n::t("status.offline"), theme::err())
        } else if v.tip == 0 {
            (crate::i18n::t("status.connecting"), theme::muted())
        } else if v.partial {
            (crate::i18n::tr("partial scan"), theme::accent_soft())
        } else if v.loaded && v.scanned > v.tip && self.tip_fresh() {
            (crate::i18n::t("status.up_to_date"), theme::ok())
        } else if v.loaded && v.scanned > v.tip {
            // Scanned past a tip that is no longer recent: the head may
            // have moved, so "up to date" would be a guess and "syncing"
            // a lie — nothing is scanning.
            (crate::i18n::tr("checking tip"), theme::accent_soft())
        } else {
            (crate::i18n::t("status.syncing"), theme::accent_soft())
        };
        // Where the daemon traffic goes. An onion URL is the one case the
        // route is not obvious from the URL alone.
        let tor_seg = (self.tor != tor::Mode::Off).then(|| {
            if tor::is_onion(&self.daemon.url) {
                (crate::i18n::tr("via tor"), theme::ok())
            } else if self.tor == tor::Mode::Only {
                (crate::i18n::tr("tor only"), theme::accent_soft())
            } else {
                (crate::i18n::tr("tor on"), theme::muted())
            }
        });
        // The node sits between the network and the state, but only when
        // the whole line still fits: `up to date` is the part that must
        // never be the one clipped off. Each separator is `  ·  `.
        let sep = "  ·  ";
        let mut used = "unlocked ".chars().count()
            + xmr_text.chars().count()
            + sep.chars().count()
            + self.network_name().chars().count()
            + sep.chars().count()
            + status.chars().count();
        if let Some((text, _)) = tor_seg {
            used += sep.chars().count() + text.chars().count();
        }
        let node = self.node_short_label();
        let show_node = !node.is_empty()
            && used + sep.chars().count() + node.chars().count() <= inner.width as usize;
        let mut sub = vec![
            Span::styled(crate::i18n::t("hero.unlocked"), theme::muted()),
            Span::styled(xmr_text, theme::text()),
            Span::styled(sep, theme::rule()),
            Span::styled(self.network_name(), theme::accent_soft()),
        ];
        if show_node {
            sub.push(Span::styled(sep, theme::rule()));
            sub.push(Span::styled(node, theme::muted()));
        }
        sub.push(Span::styled(sep, theme::rule()));
        sub.push(Span::styled(status, style));
        if let Some((text, style)) = tor_seg {
            sub.push(Span::styled(sep, theme::rule()));
            sub.push(Span::styled(text, style));
        }
        lines.push(Line::from(sub));
        if let Some((amount, bright)) = alert {
            // The line keeps its place for the whole flash and only its
            // colour changes: a line that came and went at 6Hz would be
            // unreadable, and it would re-flow the block around it.
            lines.push(Line::from(Span::styled(
                crate::trf!("+{} XMR received", self.xmr(amount)),
                if bright { theme::ok() } else { theme::muted() },
            )));
        }
        if v.partial {
            lines.push(Line::from(Span::styled(
                crate::i18n::tr("balance provisional — backfilling older history"),
                theme::muted(),
            )));
        }
        let syncing_bar =
            v.tip > 0 && v.scanned <= v.tip && inner.height >= (lines.len() as u16 + 2);
        let spark_data = if !syncing_bar
            && !self.stealth
            && v.history.len() >= 2
            && inner.height >= (lines.len() as u16 + 2)
        {
            let mut running: i128 = 0;
            let mut pts: Vec<u64> = v
                .history
                .iter()
                .rev()
                .map(|h| {
                    if h.kind == '+' {
                        running = running.saturating_add(h.amount as i128);
                    } else {
                        running = running.saturating_sub(h.amount as i128);
                    }
                    running.max(0) as u64
                })
                .collect();
            if pts.len() > 32 {
                pts = pts.split_off(pts.len() - 32);
            }
            Some(pts)
        } else {
            None
        };
        let extra_row = u16::from(syncing_bar || spark_data.is_some());
        let total_h = (lines.len() as u16 + extra_row).min(inner.height);
        let y = inner.y + inner.height.saturating_sub(total_h) / 2;
        let text_h = (lines.len() as u16).min(total_h);
        f.render_widget(
            Paragraph::new(lines).alignment(Alignment::Center),
            Rect::new(inner.x, y, inner.width, text_h),
        );
        if syncing_bar && y + text_h < inner.y + inner.height {
            let ratio = (v.scanned as f64 / v.tip as f64).clamp(0.0, 1.0);
            let gauge_w = inner.width.min(44);
            let gauge_x = inner.x + inner.width.saturating_sub(gauge_w) / 2;
            let label = format!("{:>3.0}%", ratio * 100.0);
            let gauge = LineGauge::default()
                .filled_style(Style::default().fg(theme::palette().accent))
                .unfilled_style(Style::default().fg(theme::palette().surface))
                .filled_symbol(symbols::line::THICK.horizontal)
                .unfilled_symbol(symbols::line::THICK.horizontal)
                .label(Span::styled(label, theme::accent_soft()))
                .ratio(ratio);
            f.render_widget(gauge, Rect::new(gauge_x, y + text_h, gauge_w, 1));
        } else if let Some(pts) = spark_data {
            if y + text_h < inner.y + inner.height {
                let spark_w = (pts.len() as u16).min(inner.width.min(36));
                let spark_x = inner.x + inner.width.saturating_sub(spark_w) / 2;
                let spark = Sparkline::default()
                    .data(&pts)
                    .style(Style::default().fg(theme::palette().accent_soft));
                f.render_widget(spark, Rect::new(spark_x, y + text_h, spark_w, 1));
            }
        }
    }

    pub(super) fn draw_address_card(&self, f: &mut Frame, area: Rect) {
        let inner = card(f, area, crate::i18n::t("card.address"));
        if self.view.address.is_empty() {
            f.render_widget(
                Paragraph::new(Line::styled(
                    crate::i18n::tr("no address yet"),
                    theme::muted(),
                )),
                inner,
            );
            return;
        }
        let addr = self.addr(&self.view.address);
        let w = inner.width.max(8) as usize;
        let chars: Vec<char> = addr.chars().collect();
        let mut lines: Vec<Line> = chars
            .chunks(w)
            .take(inner.height.saturating_sub(1) as usize)
            .map(|c| Line::styled(c.iter().collect::<String>(), theme::text()))
            .collect();
        lines.push(Line::from(vec![
            Span::styled(crate::i18n::tr("c copy"), theme::accent_bold()),
            Span::styled(
                format!(" · /receive {}", crate::i18n::tr("QR")),
                theme::muted(),
            ),
        ]));
        f.render_widget(Paragraph::new(lines), inner);
    }

    pub(super) fn draw_activity_card(&self, f: &mut Frame, area: Rect) {
        let v = &self.view;
        let title = match &self.hist_filter {
            // A filter hides rows, so the card says how many: a list that
            // silently shrank is how a payment looks lost.
            Some(q) => format!(
                "{} · {} of {} · {}",
                crate::i18n::tr("Recent activity"),
                v.history.len(),
                v.history_total,
                theme::clip(q, 18)
            ),
            None => format!(
                "{} · {}",
                crate::i18n::tr("Recent activity"),
                v.history.len()
            ),
        };
        let inner = card(f, area, &title);
        if inner.height == 0 {
            return;
        }
        if v.history.is_empty() {
            f.render_widget(
                Paragraph::new(Line::styled(
                    if self.hist_filter.is_some() {
                        crate::i18n::tr("nothing matches — esc clears the filter")
                    } else if v.loaded {
                        crate::i18n::tr("no transactions yet")
                    } else {
                        crate::i18n::tr("waiting for the wallet to open")
                    },
                    theme::muted(),
                )),
                inner,
            );
            return;
        }
        // Amount and date are the columns that always fit; the hash
        // takes what is left so a narrow card never shreds the numbers.
        // Height lives in the detail view: a date is what a list of
        // payments is scanned for.
        // The date gives way to nothing: a squeezed table would cut it
        // to `11-14 22`, which reads like a time without one. The hash
        // goes first instead — it confirms a row already picked.
        let compact = inner.width < 56;
        // A quote is only shown where there is width for it: in the narrow
        // card the hash already goes, and a clipped `CA$1,2…` would be a
        // number that cannot be read. The column comes from the same quote
        // as the title and the hero, so every figure on screen agrees.
        // Stealth drops the fiat column rather than masking it: a bullet
        // where a dollar figure was still tells a passer-by which rows are
        // big, and the hash it replaces is public chain data anyway.
        let fiat = !compact && !self.stealth && v.history.iter().any(|h| h.fiat.is_some());
        let amount_w: usize = if compact { 11 } else { 13 };
        let amount_col = Constraint::Length(amount_w as u16);
        // Every sortable header carries an arrow, so the row reads as a
        // set of buttons before anything is clicked; the column in use
        // carries a single arrow in the accent colour instead of the
        // double one, and its direction is visible without a status line.
        let mark = |key: HistSort| -> (&'static str, Style) {
            if self.hist_sort == key {
                (if self.hist_desc { "↓" } else { "↑" }, theme::accent_bold())
            } else {
                ("↕", theme::muted())
            }
        };
        let head = |label: &str, key: HistSort| -> Cell<'static> {
            let (arrow, style) = mark(key);
            Cell::from(Span::styled(format!("{label}{arrow}"), style))
        };
        let (widths, header) = if compact {
            (
                vec![
                    Constraint::Length(2),
                    amount_col,
                    Constraint::Length(11),
                    Constraint::Length(8),
                ],
                Row::new(vec![
                    // `±` is plus/minus: the glyph column already says in
                    // or out, so its header is the direction sort.
                    head("±", HistSort::Direction),
                    Cell::from(format!(
                        "{:>amount_w$}",
                        format!("{}{}", crate::i18n::tr("amount"), mark(HistSort::Amount).0),
                        amount_w = amount_w
                    ))
                    .style(mark(HistSort::Amount).1),
                    head(crate::i18n::tr("date"), HistSort::Date),
                    head(crate::i18n::tr("address"), HistSort::Address),
                ]),
            )
        } else {
            (
                vec![
                    Constraint::Length(2),
                    amount_col,
                    Constraint::Length(11),
                    Constraint::Length(8),
                    Constraint::Min(8),
                ],
                Row::new(vec![
                    head("±", HistSort::Direction),
                    Cell::from(format!(
                        "{:>amount_w$}",
                        format!(
                            "{}{}",
                            crate::i18n::tr("amount XMR"),
                            mark(HistSort::Amount).0
                        ),
                        amount_w = amount_w
                    ))
                    .style(mark(HistSort::Amount).1),
                    head(crate::i18n::tr("date"), HistSort::Date),
                    head(crate::i18n::tr("address"), HistSort::Address),
                    // The hash gives way to the fiat figure: a clipped hash
                    // confirms a row already picked, while the worth of a
                    // payment is what a list is scanned for. The full hash
                    // is in the detail view and behind `c`.
                    if fiat {
                        head(crate::i18n::tr("fiat"), HistSort::Fiat)
                    } else {
                        Cell::from(crate::i18n::tr("hash"))
                    },
                ]),
            )
        };
        let header = header.style(theme::muted());
        let items: Vec<Row> = v
            .history
            .iter()
            .map(|h| {
                let incoming = h.kind == '+';
                // The row the payment alert is about blinks with the hero,
                // so the amount can be found where the payment is instead
                // of only in the card at the top.
                let blink = match self.paid_flash() {
                    Some((_, bright)) if self.paid_row.as_deref() == Some(h.tx_hash.as_str()) => {
                        Some(bright)
                    }
                    _ => None,
                };
                let mark_style = match blink {
                    Some(true) => theme::ok(),
                    Some(false) => theme::accent_soft(),
                    None => theme::text(),
                };
                let (glyph, gstyle) = if incoming {
                    (theme::IN, theme::ok())
                } else {
                    (theme::OUT, theme::muted())
                };
                // A payment that landed on a subaddress the CLI handed
                // out is the one worth spotting, so it is the one that
                // gets colour; `main` stays quiet but always says so.
                let (addr, addr_style) = if self.stealth {
                    (HIDDEN.to_string(), theme::muted())
                } else if h.subaddress.is_some() {
                    (h.sub_label(), theme::accent())
                } else {
                    (h.sub_label(), theme::muted())
                };
                let mut cells = vec![
                    Cell::from(Span::styled(glyph, gstyle)),
                    Cell::from(Span::styled(
                        format!("{:>amount_w$}", self.xmr(h.amount)),
                        mark_style,
                    )),
                    Cell::from(if h.pending() {
                        Span::styled(crate::i18n::tr("pending"), theme::accent_soft())
                    } else if blink.is_some() {
                        Span::styled(history_date(h.time), mark_style)
                    } else {
                        Span::styled(history_date(h.time), theme::muted())
                    }),
                    Cell::from(Span::styled(addr, addr_style)),
                ];
                if !compact {
                    if fiat {
                        match &h.fiat {
                            Some(v) => cells.push(Cell::from(Span::styled(v.as_str(), mark_style))),
                            // No price for that block: blank, never zero.
                            None => cells.push(Cell::from("")),
                        }
                    } else {
                        cells.push(Cell::from(theme::clip(&h.tx_hash, 18)));
                    }
                }
                Row::new(cells).style(theme::text())
            })
            .collect();
        let mut table = Table::new(items, widths)
            .column_spacing(2)
            .highlight_symbol(Span::styled(
                format!("{} ", theme::SEL),
                theme::accent_bold(),
            ))
            .row_highlight_style(
                Style::default()
                    .bg(theme::palette().surface)
                    .add_modifier(Modifier::BOLD),
            );
        // A short card spends its last two rows on the header and shows
        // no transactions at all. Rows are the point; labels are not.
        if inner.height >= 3 {
            table = table.header(header);
        }
        let mut state = TableState::default();
        state.select(Some(self.hist_sel));
        f.render_stateful_widget(table, inner, &mut state);
        render_scrollbar(f, inner, self.view.history.len(), self.hist_sel);

        // Targets come from what was actually drawn: the header sits on
        // the first row when there is room for it, and a click on a body
        // row maps through the offset the table settled on, so a scrolled
        // list still answers for the row under the pointer.
        let head = u16::from(inner.height >= 3);
        if head == 1 {
            self.hit(
                Rect::new(inner.x, inner.y, 2, 1),
                Hit::HistorySort(HistSort::Direction),
            );
            let mut x = inner.x + 2 + 2; // glyph column + column spacing
            self.hit(
                Rect::new(x, inner.y, amount_w as u16, 1),
                Hit::HistorySort(HistSort::Amount),
            );
            x += amount_w as u16 + 2;
            self.hit(
                Rect::new(x, inner.y, 11, 1),
                Hit::HistorySort(HistSort::Date),
            );
            x += 11 + 2;
            self.hit(
                Rect::new(x, inner.y, 8, 1),
                Hit::HistorySort(HistSort::Address),
            );
            if fiat {
                // The last column is whatever width is left, so its click
                // target runs to the edge of the card.
                x += 8 + 2;
                self.hit(
                    Rect::new(x, inner.y, inner.width.saturating_sub(x - inner.x), 1),
                    Hit::HistorySort(HistSort::Fiat),
                );
            }
        }
        let offset = state.offset();
        let visible = inner.height.saturating_sub(head) as usize;
        for r in 0..visible {
            let i = offset + r;
            if i >= v.history.len() {
                break;
            }
            self.hit(
                Rect::new(inner.x, inner.y + head + r as u16, inner.width, 1),
                Hit::HistoryRow(i),
            );
        }
    }
}
