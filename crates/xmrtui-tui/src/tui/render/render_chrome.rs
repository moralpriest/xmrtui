use super::*;

impl App {
    pub fn draw(&self, f: &mut Frame) {
        // Click targets describe this frame only.
        self.hits.borrow_mut().clear();
        let area = f.area();
        f.render_widget(
            Block::default().style(Style::default().bg(theme::palette().bg)),
            area,
        );

        // The tab row is drawn only when every tab fits whole: a row cut at
        // the last tab hides the newest screen from the one place that names
        // it, and the names change width with the language.
        let show_tabs =
            self.unlocked && area.height >= 26 && area.width >= tabs_width(crate::i18n::current());
        // Let the `/` palette expand with the terminal height while leaving
        // room for the header, tabs, hero/body, borders and footer; when more
        // commands match than fit, `draw_palette` scrolls through all of them.
        let chrome = 1 + u16::from(show_tabs) + 1 + 2;
        let max_palette = area
            .height
            .saturating_sub(chrome + 8)
            .max((MENU_MAX as u16).min(area.height.saturating_sub(chrome)))
            as usize;
        let palette_rows = if self.menu_open() {
            self.menu_matches().len().min(max_palette) as u16
        } else {
            0
        };
        let rows = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(if show_tabs { 1 } else { 0 }),
            Constraint::Min(0),
            Constraint::Length(if palette_rows > 0 {
                palette_rows + 2
            } else {
                0
            }),
            Constraint::Length(1),
        ])
        .split(area);

        self.draw_title(f, rows[0]);
        if show_tabs {
            self.draw_tabs(f, rows[1]);
        }
        let body = rows[2];
        let (pane_body, drawer_area) = if self.unlocked
            && self.debug_drawer
            && self.pane != Pane::Debug
            && body.height >= 12
        {
            let split = Layout::vertical([Constraint::Percentage(55), Constraint::Percentage(45)])
                .split(body);
            (split[0], Some(split[1]))
        } else {
            (body, None)
        };
        let body = pane_body;

        // Draw overlays in the exact same precedence order as `handle_key`
        // and `active_overlay`, guarding wallet-scoped overlays behind
        // `self.unlocked` so they can never render over the lock screen.
        let mut cursor = None;
        if self.pending_backup.is_some() {
            self.draw_backup(f, body);
        } else if self.unlocked && self.node_opts.is_some() {
            self.draw_node_opts(f, body);
        } else if self.add_node.is_some() {
            cursor = self.draw_add_node(f, body);
        } else if self.unlocked && self.pw_change.is_some() {
            cursor = self.draw_password(f, body);
        } else if self.unlocked && self.delete_account_card.is_some() {
            cursor = self.draw_delete_account(f, body);
        } else if self.wallet_file_card.is_some() {
            cursor = self.draw_wallet_file(f, body);
        } else if self.unlocked && self.seed_card.is_some() {
            cursor = self.draw_seed(f, body);
        } else if self.unlocked && self.donate_card.is_some() {
            cursor = self.draw_donate(f, body);
        } else if self.unlocked && self.request_card.is_some() {
            cursor = self.draw_request(f, body);
        } else if self.unlocked && (self.contact_add.is_some() || self.contact_picker.is_some()) {
            cursor = self.draw_contact_picker(f, body);
        } else if self.unlocked && self.asset_picker.is_some() {
            self.draw_asset_picker(f, body);
        } else if self.unlocked && self.payout_picker.is_some() {
            self.draw_payout_picker(f, body);
        } else if self.fiat_picker.is_some() {
            self.draw_fiat_picker(f, body);
        } else if self.unlocked && (self.keys_card.is_some() || self.keys_auth.is_some()) {
            cursor = self.draw_keys_card(f, body);
        } else if self.unlocked && self.account_picker.is_some() {
            self.draw_account_picker(f, body);
        } else if self.lang_picker.is_some() {
            self.draw_lang_picker(f, body);
        } else if self.theme_picker.is_some() {
            self.draw_theme_picker(f, body);
        } else if self.fee_picker.is_some() {
            self.draw_fee_picker(f, body);
        } else if self.network_picker.is_some() {
            self.draw_network_picker(f, body);
        } else if self.show_help {
            self.draw_help(f, body);
        } else if !self.unlocked {
            cursor = match self.lock_pane {
                Some(Pane::Node) => self.draw_node(f, body),
                _ if self.form_open => self.draw_unlock(f, body),
                _ if self.pane == Pane::Debug => self.draw_debug(f, body),
                _ => {
                    self.draw_welcome(f, body);
                    None
                }
            };
        } else if self.pane == Pane::Balance && !self.show_tx {
            self.draw_welcome(f, body);
        } else {
            cursor = match self.pane {
                Pane::Balance => self.draw_balance(f, body),
                Pane::Send => self.draw_send(f, body),
                Pane::Receive => self.draw_receive(f, body),
                Pane::Swap => self.draw_swap(f, body),
                Pane::Node => self.draw_node(f, body),
                Pane::Local => self.draw_local(f, body),
                Pane::Miner => self.draw_miner(f, body),
                Pane::Outputs => self.draw_outputs(f, body),
                Pane::Debug => self.draw_debug(f, body),
            };
        }

        if let Some(drawer) = drawer_area {
            let _ = self.draw_debug(f, drawer);
        }
        if palette_rows > 0 {
            self.draw_palette(f, rows[3]);
        }
        let footer_cursor = self.draw_footer(f, rows[4]);
        // One cursor, and it belongs to whatever owns the keyboard: the
        // focused field, else the `/` prompt.
        let cursor = if self.focus.is_some() {
            cursor.or(footer_cursor)
        } else {
            footer_cursor
        };
        if let Some(pos) = cursor {
            f.set_cursor_position(pos);
        }
    }

    pub(super) fn draw_tabs(&self, f: &mut Frame, area: Rect) {
        let lang = crate::i18n::current();
        self.draw_tabs_for(f, area, lang);
    }

    /// `draw_tabs` with the language as an argument, so a test can draw the
    /// row in every language without moving the process-global setting the
    /// other render tests draw with.
    pub(crate) fn draw_tabs_for(&self, f: &mut Frame, area: Rect, lang: crate::i18n::Lang) {
        let tabs_spec = tab_spec(lang);
        let selected = tabs_spec
            .iter()
            .position(|(_, _, p)| *p == self.pane)
            .unwrap_or(0);
        let titles: Vec<Line> = tabs_spec
            .iter()
            .enumerate()
            .map(|(i, (num, name, _))| {
                if i == selected {
                    Line::from(vec![
                        Span::styled(format!(" {num} "), theme::accent_bold()),
                        Span::styled(
                            format!("{name} "),
                            theme::text().add_modifier(Modifier::BOLD),
                        ),
                    ])
                } else {
                    Line::from(vec![
                        Span::styled(format!(" {num} "), theme::accent_soft()),
                        Span::styled(format!("{name} "), theme::muted()),
                    ])
                }
            })
            .collect();
        let tabs = Tabs::new(titles)
            .select(selected)
            .style(Style::default().bg(theme::palette().bg))
            .highlight_style(Style::default().bg(theme::palette().surface))
            .divider(Span::styled("·", theme::rule()))
            .padding("", "");
        f.render_widget(tabs, area);

        // Register click targets matching each tab's rendered width.
        let mut x = area.x;
        for (i, (num, name, pane)) in tabs_spec.iter().enumerate() {
            let w = (Line::from(format!(" {num} {name} ")).width() as u16)
                .min(area.right().saturating_sub(x));
            if w > 0 {
                self.hit(Rect::new(x, area.y, w, 1), Hit::Tab(*pane));
            }
            x = x.saturating_add(w);
            if i + 1 < tabs_spec.len() {
                x = x.saturating_add(1); // divider
            }
        }
    }

    pub(super) fn draw_title(&self, f: &mut Frame, area: Rect) {
        let v = &self.view;
        // The row is one line, so both halves have to know what fits:
        // segments drop from the right before they collide with the left.
        let mut left = vec![Span::styled(
            " xmrtui",
            theme::text().add_modifier(Modifier::BOLD),
        )];
        if area.width >= 44 {
            left.push(Span::styled("  ·  ", theme::rule()));
            left.push(Span::styled(
                format!("{}  ·  ", self.network_name()),
                theme::accent_bold(),
            ));
        }
        // The status is tracked, not inferred: a set URL with no tip is
        // either still dialling or already failed, never "0% progress".
        //
        // The node is named beside the state, but only once unlocked: the
        // lock screen has a dedicated node row with its height and probe,
        // and repeating it above the tagline would crowd both.
        let node = self.node_short_label();
        let show_node = self.unlocked && area.width >= 56 && !node.is_empty();
        let mut named_in_status = false;
        match (&self.daemon.status, self.daemon.url.is_empty(), v.tip) {
            (_, true, _) => {
                left.push(Span::styled(
                    format!("○ {}", crate::i18n::tr("no daemon")),
                    theme::muted(),
                ));
            }
            (ConnStatus::Failed, _, _) => {
                let why = if self.daemon.error.is_empty() {
                    "failed".to_string()
                } else {
                    self.daemon.error.clone()
                };
                left.push(Span::styled(format!("✗ {why}"), theme::err()));
            }
            (_, _, tip) if tip > 0 && !self.unlocked => {
                // A tip with no wallet open: the chain is reachable, but
                // nothing is syncing — sync means wallet scanning, and
                // `scanned` is 0 until a wallet exists.
                left.push(Span::styled(
                    format!("● {}", crate::i18n::tr("connected")),
                    theme::ok(),
                ));
            }
            // `scanned` is one past the last scanned block, so a wallet
            // that has the tip block is only done at `tip + 1` — and only
            // against a tip that was read recently.
            (_, _, tip) if tip > 0 && !v.partial && v.scanned > tip && self.tip_fresh() => {
                left.push(Span::styled(
                    format!("● {}", crate::i18n::tr("synced")),
                    theme::ok(),
                ));
            }
            (_, _, tip) if tip > 0 && !v.partial && v.scanned > tip => {
                // Caught up with a height nobody has re-read: the chain
                // has probably mined since, so this is not the head.
                let age = self
                    .tip_age_text()
                    .unwrap_or_else(|| crate::i18n::tr("a while").to_string());
                left.push(Span::styled(
                    format!(
                        "● {} {age} {}",
                        crate::i18n::tr("tip"),
                        crate::i18n::tr("old")
                    ),
                    theme::muted(),
                ));
            }
            (_, _, 0) => {
                if show_node {
                    // The label is friendlier than the clipped host and is
                    // what the node list and hero use.
                    left.push(Span::styled(
                        format!("… {} {node}", crate::i18n::tr("connecting")),
                        theme::muted(),
                    ));
                    named_in_status = true;
                } else {
                    let host = self
                        .daemon
                        .url
                        .trim_start_matches("http://")
                        .trim_start_matches("https://");
                    left.push(Span::styled(
                        format!(
                            "… {} {}",
                            crate::i18n::tr("connecting"),
                            theme::clip(host, 32)
                        ),
                        theme::muted(),
                    ));
                }
            }
            _ => {
                // The draw loop already ticks every 100ms, so the spinner
                // advances without any extra wakeup.
                let i = (self.born.elapsed().as_millis() / SPIN_MS) as usize % theme::SPIN.len();
                left.push(Span::styled(
                    format!(
                        "{} {} {}%",
                        theme::SPIN[i],
                        crate::i18n::tr(v.phase.word()),
                        v.scan_pct
                    ),
                    theme::accent(),
                ));
            }
        }
        // A failed dial already has a sentence; the node name would make it
        // longer without answering which host failed (the error names it).
        let mut node_appended = false;
        if show_node && !named_in_status && self.daemon.status != ConnStatus::Failed {
            left.push(Span::styled(" · ", theme::rule()));
            left.push(Span::styled(node, theme::muted()));
            node_appended = true;
        }
        // `scanned` only exists once a wallet is open; before that it
        // is a permanent 0 that reads as stuck progress. Speed is pushed
        // first so a narrow pane drops tip and scanned before it.
        let mut right: Vec<String> = Vec::new();
        if v.tip > 0 && self.unlocked {
            // Only while there is work left: a caught-up wallet has no
            // time to count down, whatever the last measurement said. And
            // only once a rate has been measured — a scan that has not been
            // sampled yet is not a stalled one.
            if v.partial || v.scanned <= v.tip {
                if v.rate > 0.0 {
                    right.push(rate_text(v.rate));
                } else if v.rate_known {
                    right.push(crate::i18n::tr("stalled").to_string());
                }
                if let Some(eta) = v.eta {
                    right.push(format!("eta {}", eta_text(eta)));
                }
            }
            right.push(crate::trf!(
                "{} {}",
                crate::i18n::tr("tip"),
                theme::num(v.tip)
            ));
            if !self.tip_fresh() {
                if let Some(age) = self.tip_age_text() {
                    right.push(format!("{age} {}", crate::i18n::tr("old")));
                }
            }
            right.push(crate::trf!(
                "{} {}",
                crate::i18n::tr("scanned"),
                theme::num(v.scanned)
            ));
        } else if v.tip > 0 {
            right.push(crate::trf!(
                "{} {}",
                crate::i18n::tr("tip"),
                theme::num(v.tip)
            ));
        } else {
            right.push(crate::i18n::tr("waiting for a daemon").to_string());
        }
        // The fiat quote is kept ahead of the chain's counters when the
        // row is narrow: losing the rate is the user-visible failure, while
        // tip/scanned can be read in the balance card. Chain segments are
        // trimmed from the end first; only if the quote alone still does
        // not fit does it yield.
        let fiat = v.fiat.as_deref();
        let mut left_w: usize = left.iter().map(|s| s.content.chars().count()).sum();
        let mut right_text = right.join(" · ");
        let with_fiat = |chain: &str, fiat: Option<&str>| -> String {
            match (chain.is_empty(), fiat) {
                (true, Some(f)) => f.to_string(),
                (false, Some(f)) => format!("{chain} · {f}"),
                (_, None) => chain.to_string(),
            }
        };
        while left_w + with_fiat(&right_text, fiat).chars().count() + 3 > area.width as usize {
            if right.pop().is_some() {
                right_text = right.join(" · ");
            } else {
                break;
            }
        }
        // If a long node name on the left still crowds out the fiat quote,
        // drop the node suffix from the title bar first: the hero card right
        // below already names the node, whereas losing the quote leaves no
        // rate on screen.
        if fiat.is_some()
            && node_appended
            && left_w + with_fiat(&right_text, fiat).chars().count() + 3 > area.width as usize
        {
            left.truncate(left.len().saturating_sub(2));
            left_w = left.iter().map(|s| s.content.chars().count()).sum();
        }
        let mut final_right = with_fiat(&right_text, fiat);
        if fiat.is_some() && left_w + final_right.chars().count() + 3 > area.width as usize {
            final_right = right_text.clone();
        }
        f.render_widget(Paragraph::new(Line::from(left)).style(theme::bar()), area);
        if !final_right.is_empty() {
            f.render_widget(
                Paragraph::new(Line::styled(format!(" {final_right} "), theme::muted()))
                    .style(theme::bar())
                    .alignment(Alignment::Right),
                area,
            );
        }
    }

    pub(super) fn draw_palette(&self, f: &mut Frame, area: Rect) {
        let matches = self.menu_matches();
        let sel = self.menu_sel.min(matches.len().saturating_sub(1));
        let visible = area.height.saturating_sub(2) as usize;
        let scrollable = matches.len() > visible && visible > 0;
        let title = if scrollable {
            format!(
                "{} · {}/{} · ↑↓",
                crate::i18n::tr("commands"),
                sel + 1,
                matches.len()
            )
        } else {
            crate::i18n::tr("commands").to_string()
        };
        let inner = card(f, area, &title);
        let visible = inner.height as usize;
        if visible == 0 || matches.is_empty() {
            return;
        }
        let top = sel
            .saturating_sub(visible.saturating_sub(1))
            .min(matches.len().saturating_sub(visible.min(matches.len())));
        let scrollable = matches.len() > visible;
        let row_w = inner.width.saturating_sub(u16::from(scrollable));
        for (i, m) in matches.iter().enumerate().skip(top).take(visible) {
            let active = i == sel;
            let name = format!("/{}", m.name);
            let mut desc_text = crate::i18n::tr(m.desc).to_string();
            let extra: Vec<String> = m
                .aliases()
                .iter()
                .filter(|a| !desc_text.contains(&format!("/{a}")))
                .map(|a| format!("/{a}"))
                .collect();
            if !extra.is_empty() {
                desc_text.push_str(&format!(" (aliases: {})", extra.join(", ")));
            }
            let desc = theme::clip(
                &desc_text,
                (row_w as usize).saturating_sub(name.chars().count().max(11) + 3),
            );
            let (name_st, desc_st) = if active {
                (theme::chip(), theme::chip())
            } else {
                (theme::text(), theme::muted())
            };
            let mut spans = vec![
                Span::raw(" "),
                Span::styled(format!("{name:<11}"), name_st),
                Span::styled(format!(" {desc}"), desc_st),
            ];
            if active {
                // Pad the highlighted row out to the full width so the
                // chip reads as a solid bar.
                let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
                spans.push(Span::styled(
                    " ".repeat((row_w as usize).saturating_sub(used)),
                    theme::chip(),
                ));
            }
            let row = Rect::new(inner.x, inner.y + (i - top) as u16, row_w, 1);
            self.hit(row, Hit::Menu(i));
            f.render_widget(Paragraph::new(Line::from(spans)), row);
        }
        if scrollable {
            render_scrollbar(f, inner, matches.len(), sel);
        }
    }

    /// Style a footer hint string (`"tab field  enter quote  ·  esc back"`) so
    /// key tokens stand out in accent bold while labels stay muted and `·`
    /// dividers stay subtle — preserving exact character positions.
    pub(super) fn styled_hints(hints: &str) -> Line<'static> {
        let mut spans = vec![Span::styled(" ".to_string(), theme::muted())];
        for (gi, group) in hints.split("  ·  ").enumerate() {
            if gi > 0 {
                spans.push(Span::styled("  ·  ".to_string(), theme::rule()));
            }
            for (pi, part) in group.split("  ").enumerate() {
                if pi > 0 {
                    spans.push(Span::styled("  ".to_string(), theme::muted()));
                }
                if let Some((key, rest)) = part.split_once(' ') {
                    spans.push(Span::styled(key.to_string(), theme::accent_bold()));
                    spans.push(Span::styled(format!(" {rest}"), theme::muted()));
                } else {
                    spans.push(Span::styled(part.to_string(), theme::accent_bold()));
                }
            }
        }
        Line::from(spans)
    }

    pub(super) fn draw_footer(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let typing = !self.prompt.is_empty() || self.naming.is_some() || self.out_naming.is_some();
        let prefix = if self.naming.is_some() {
            crate::trf!(" name sub {}: ", self.naming.unwrap_or(0))
        } else if self.out_naming.is_some() {
            crate::i18n::tr(" name coin: ").to_string()
        } else {
            " ".to_string()
        };
        let left = if typing {
            Line::from(vec![
                Span::styled(prefix.clone(), theme::accent_bold()),
                Span::styled(self.prompt.clone(), theme::text()),
            ])
        } else {
            let base = crate::i18n::tr(self.hints());
            let hint = if self.footer_has_debug_hint() {
                // Lead with the drawer toggle so the right-aligned status
                // cannot cover it on panes with a long hint row.
                format!("` debug  ·  {base}")
            } else {
                base.to_string()
            };
            Self::styled_hints(&hint)
        };
        f.render_widget(Paragraph::new(left).style(theme::bar()), area);
        // Right-aligned so a long scan status does not paint over the
        // hint on the left of the same row.
        f.render_widget(
            Paragraph::new(self.status_line())
                .style(theme::bar())
                .alignment(Alignment::Right),
            area,
        );
        // The prompt cursor only matters when no field has the keyboard.
        if typing && self.focus.is_none() {
            let col = prefix.chars().count() as u16 + self.prompt.chars().count() as u16;
            Some(Position::new(area.x + col, area.y))
        } else {
            None
        }
    }

    /// Whether the `` ` `` debug-drawer toggle may act while the current
    /// hint row is showing: unlocked, on a pane (not the debug console
    /// itself) and with no overlay, form or focused field owning the keys.
    pub(super) fn footer_has_debug_hint(&self) -> bool {
        self.unlocked
            && self.pane != Pane::Debug
            && self.prompt.is_empty()
            && self.naming.is_none()
            && self.out_naming.is_none()
            && self.pending_backup.is_none()
            && !self.show_help
            && self.lock_pane.is_none()
            && !self.form_open
            && self.fiat_picker.is_none()
            && self.keys_auth.is_none()
            && self.keys_card.is_none()
            && self.account_picker.is_none()
            && self.theme_picker.is_none()
            && self.lang_picker.is_none()
            && self.fee_picker.is_none()
            && self.network_picker.is_none()
            && self.asset_picker.is_none()
            && self.payout_picker.is_none()
            && self.contact_picker.is_none()
            && self.node_opts.is_none()
            && self.donate_card.is_none()
            && self.delete_account_card.is_none()
            && self.wallet_file_card.is_none()
            && self.seed_card.is_none()
            && self.pw_change.is_none()
            && self.request_card.is_none()
            && self.add_node.is_none()
    }

    /// Context-aware key hints. Kept short so the status on the right of
    /// the same row stays readable.
    pub(super) fn hints(&self) -> &'static str {
        if self.pending_backup.is_some() {
            return "c copies  enter acknowledge — these words are not saved anywhere else";
        }
        if self.show_help {
            return "esc back";
        }
        // The list is a mode of its own: the dashboard keys below it are
        // not live, so naming them would be a lie. The plain letters are
        // named only once they act, matching the hint inside the card.
        if self.fiat_picker.is_some() {
            return if self.fiat_command_letter('p') {
                "↑↓ pick  enter quote  ·  p pin  s sort  ·  esc"
            } else {
                "type filter  ↑↓ pick  enter quote  ·  esc"
            };
        }
        if self.keys_card.is_some() {
            return "b backup  ·  v copy view key  ·  s copy spend key  ·  esc close";
        }
        if self.keys_auth.is_some() {
            return "type the file password  enter reveals  esc cancels";
        }
        if self.account_picker.is_some() {
            return "↑↓ pick  enter switch/create  esc close";
        }
        if self.theme_picker.is_some()
            || self.lang_picker.is_some()
            || self.fee_picker.is_some()
            || self.network_picker.is_some()
        {
            return "↑↓ preview  enter apply  esc cancel";
        }
        if self.asset_picker.is_some() {
            return "type filter  ↑↓ pick  enter take  ·  esc";
        }
        if self.payout_picker.is_some() {
            return "↑↓ pick  enter take  ·  esc";
        }
        if self.add_node.is_some() {
            return "tab field  enter connect  esc cancel";
        }
        if self.lock_pane == Some(Pane::Node) {
            return "↑↓ pick  enter  a add  n net  r re-test  tab custom  esc back";
        }
        if self.pw_change.is_some() {
            return "tab field  enter change  esc cancel";
        }
        if self.delete_account_card.is_some() {
            return "type the file password  enter deletes  esc cancels";
        }
        if let Some(card) = &self.wallet_file_card {
            return match card.action {
                WalletFileAction::Delete => "type the file password  enter deletes  esc cancels",
                WalletFileAction::Rename { .. } => {
                    "type the file password  enter renames  esc cancels"
                }
            };
        }
        if self.seed_card.is_some() {
            return if self.seed_words.is_some() {
                "c copies the words  ·  enter or esc puts them away"
            } else {
                "type the file password  enter reveals  esc cancels"
            };
        }
        if self.form_open {
            return "tab field  enter  esc back";
        }
        // The shelf is the whole screen here, so its one-key actions are
        // named where they are used rather than only in the help card.
        if !self.unlocked && !self.wallet_files.is_empty() {
            return "↑↓ pick  enter unlock  ·  c create  r rename  d delete  ·  q quit";
        }
        if !self.unlocked {
            return "c create  ·  / commands  ·  q quit";
        }
        if self.focus.is_some() {
            // The swap's three address actions are chords, so they work
            // while the payout field owns the keys — which is where they
            // are wanted.
            if self.pane == Pane::Swap {
                // Enter does two things on this form, so the hint names
                // both: a list on the pair and on receive-to, the quote
                // everywhere else. The address actions stay chords: this
                // form's fields take letters, and `n` is one of them. On
                // the amount field `r` re-quotes, because a digit-only
                // field has no use for the letter.
                if self.focus == Some(Focus::SwAmount) {
                    return "tab field  enter quote/create  r re-quote  f rate  g rail  h history  ·  ^n new address";
                }
                return "tab field  enter pick/quote  ↑↓ chain  f rate  h history  ·  ^n new address";
            }
            if self.pane == Pane::Send && self.focus == Some(Focus::SFrom) {
                return "↑↓ pick address  tab field  enter review  esc back";
            }
            if self.pane == Pane::Node {
                return "↑↓ pick  enter  a add  n net  r re-test  tab custom  esc back";
            }
            return "tab next field  enter  esc back";
        }
        // Stealth and the fiat quote are one key each, named here because
        // a toggle nobody can find is a toggle nobody turns off.
        match self.pane {
            // The detail is its own screen: the dashboard toggles would
            // read as if they acted on it, and the way out is the one
            // key the card already names.
            Pane::Balance if self.show_tx => {
                "c copy  ·  o explorer  ·  w close  ·  enter / esc back"
            }
            Pane::Balance if self.stealth => {
                "tab/←→ tabs  ·  type /  ·  s stealth off  ·  w/esc close  ·  q quit"
            }
            Pane::Balance if !self.view.fiat_on && self.view.fiat.is_none() => {
                "tab/←→ tabs  ·  type /  ·  f fiat on  ·  s stealth  ·  w/esc close  ·  q quit"
            }
            Pane::Balance => {
                "tab/←→ tabs  ·  type /  ·  f fiat off  ·  s stealth  ·  w/esc close  ·  q quit"
            }
            Pane::Send => "tab field  ^A batch  ^O contacts  enter review  esc back",
            Pane::Receive => "n new  r name  ^O contacts  ↑↓ switch  ·  c copy  ·  esc back",
            Pane::Swap if self.swap.history_open => {
                "↑↓ select  enter inspect/refresh  d delete  h/esc back"
            }
            Pane::Swap if self.swap.trade.as_ref().is_some_and(|t| t.status.done()) => {
                "c copy address  ·  enter re-quote  ·  h history  ·  tab edit  ·  esc back"
            }
            Pane::Swap if self.swap.trade.is_some() => {
                "c copy address  ·  enter refresh status  ·  h history  ·  tab edit  ·  esc back"
            }
            Pane::Swap => {
                "tab field  enter pick/quote  f rate  h history  ↑↓ chain  ·  ^n new address"
            }
            Pane::Node => "↑↓ pick  enter  a add  n net  r re-test  tab custom  esc back",
            Pane::Local if self.local_service_active => {
                "enter connect  ·  s service  ·  b bootstrap  ·  o settings  ·  esc back"
            }
            Pane::Local => {
                "enter start/connect  ·  x stop  ·  s service  ·  b bootstrap  ·  o settings  ·  esc back"
            }
            Pane::Miner if self.miner_running => "enter stop  p pool  ·  esc back (keeps mining)",
            Pane::Miner => "enter start  p pool  ·  esc back",
            Pane::Outputs => "↑↓ row  ·  r name  ·  f freeze/thaw  ·  s pick for send  ·  esc back",
            Pane::Debug => "clear  ·  status  ·  esc back",
        }
    }

    // -- dashboard -------------------------------------------------------
}
