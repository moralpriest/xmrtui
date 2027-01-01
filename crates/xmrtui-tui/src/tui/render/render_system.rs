use super::*;

impl App {
    pub(super) fn draw_debug(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let d = &self.daemon;
        let area = card(f, area, crate::i18n::tr("debug"));
        let mut head = Form::new(area);
        head.kv(
            crate::i18n::tr("daemon"),
            if d.url.is_empty() {
                "not connected"
            } else {
                d.url.as_str()
            },
            theme::text(),
        );
        head.kv(
            crate::i18n::tr("chain"),
            &format!(
                "{} {}  {} {}  {}",
                crate::i18n::tr("tip"),
                theme::num(d.height),
                crate::i18n::tr("scanned"),
                theme::num(d.scanned),
                if d.status == ConnStatus::Failed {
                    crate::i18n::tr("offline")
                } else if d.tip_stale {
                    crate::i18n::tr("tip stale — head not confirmed")
                } else if d.synced {
                    crate::i18n::tr("synced")
                } else if d.partial {
                    crate::i18n::tr("backfilling (balance provisional)")
                } else {
                    crate::i18n::tr("syncing")
                }
            ),
            theme::muted(),
        );
        head.kv(
            crate::i18n::tr("batch"),
            if d.stats.is_empty() {
                "—"
            } else {
                d.stats.as_str()
            },
            theme::muted(),
        );
        head.kv(
            crate::i18n::tr("wallet"),
            if self.unlocked {
                crate::i18n::tr("open")
            } else {
                crate::i18n::tr("locked")
            },
            if self.unlocked {
                theme::ok()
            } else {
                theme::muted()
            },
        );
        head.kv(
            crate::i18n::tr("network"),
            self.network_name(),
            theme::accent_bold(),
        );
        let (lines, _) = head.finish();
        let head_h = (lines.len() as u16).min(area.height);
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(area.x, area.y, area.width, head_h),
        );
        let log_area = Rect::new(
            area.x,
            area.y + head_h,
            area.width,
            area.height.saturating_sub(head_h),
        );
        if log_area.height == 0 {
            return None;
        }
        if self.stealth {
            f.render_widget(
                Paragraph::new(Line::styled("  log hidden in stealth mode", theme::muted())),
                Rect::new(log_area.x, log_area.y, log_area.width, 1),
            );
            return None;
        }
        let shown = log_area.height as usize;
        let end = self.log.len().saturating_sub(self.log_scroll);
        let start = end.saturating_sub(shown);
        for (i, line) in self.log.iter().skip(start).take(end - start).enumerate() {
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(format!("  {} ", line.at), theme::muted()),
                    Span::styled(line.sev.glyph(), line.sev.style()),
                    Span::styled(format!(" {}", line.text), line.sev.style()),
                ])),
                Rect::new(log_area.x, log_area.y + i as u16, log_area.width, 1),
            );
        }
        None
    }

    // -- unlock ----------------------------------------------------------

    pub(super) fn draw_mark(&self, f: &mut Frame, area: Rect, large: bool) {
        // Exact encode size. Halfblocks do not scale.
        let (w, h, proto) = if large {
            (LOGO_W, LOGO_H, &self.logo)
        } else {
            (LOGO_SM_W, LOGO_SM_H, &self.logo_sm)
        };
        let la = Rect::new(area.x, area.y, area.width.min(w), area.height.min(h));
        match proto {
            // halfblocks, picked at startup
            Some(proto) => {
                f.render_widget(proto, la);
            }
            None => {
                let lines: Vec<Line> = ASCII_LOGO
                    .iter()
                    .map(|l| Line::styled(format!("  {l}"), theme::accent()))
                    .collect();
                f.render_widget(Paragraph::new(lines), la);
            }
        }
    }

    pub(super) fn draw_unlock(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        // One centered card, capped at a comfortable reading width. The
        // logo is a right-hand column and only when there is room: the
        // form is the thing that must never be clipped.
        let w = area.width.min(100);
        // Two border columns and the card's two-column pad either side.
        let inner_w = w.saturating_sub(6);
        // The mark, the pad either side of it and the rule between the
        // columns: a gap alone still let the artwork sit on the fields.
        let logo_w = if inner_w >= 86 { LOGO_SM_W + 3 } else { 0 };
        let form_w = inner_w.saturating_sub(logo_w);
        // Build the form at an origin we do not draw at yet, so its
        // height can decide the card's: a fixed 24-row box stranded the
        // fields at the top of a mostly empty card. `translate` moves the
        // cursor to wherever the card lands.
        let mut form = Form::new(Rect::new(0, 0, form_w, 1));
        form.set_focus(self.focus);
        form.kv("network", self.network_name(), theme::accent_bold());
        form.blank();
        form.field("name", Focus::UName, &self.u_name, false);
        // The password belongs with the name, not under the shelf: both
        // are inputs, the list only chooses which file they open. Leaving
        // it below the list stranded it between two blocks of air.
        form.field("password", Focus::UPassword, &self.u_password, true);
        if self.unlock_mode == UnlockMode::Create && passphrase_supported() {
            form.field("passphrase", Focus::UPassphrase, &self.u_passphrase, true);
        }
        if self.unlock_mode == UnlockMode::Restore {
            // Live word count: catches truncated pastes before unlock.
            let n = self.u_seed.split_whitespace().count();
            let label = if n > 0 {
                format!("seed {n} words")
            } else {
                "seed 24 or 25 words".to_string()
            };
            form.field_wrapped(&label, Focus::USeed, &self.u_seed);
            if passphrase_supported() {
                form.field("passphrase", Focus::UPassphrase, &self.u_passphrase, true);
            }
            form.field("restore height", Focus::UHeight, &self.u_height, false);
        }
        if self.unlock_mode == UnlockMode::Open {
            // Below the fields it fills: the highlighted file is *what*
            // the name and password above are for.
            self.draw_wallet_picker(&mut form);
        } else {
            form.field("daemon", Focus::UDaemon, &self.u_daemon, false);
        }
        // A hairline separates the form from the dead reckoning below it:
        // the node row is state the app already has, not something to
        // fill in.
        form.blank();
        form.hairline();
        self.draw_node_row(&mut form);
        // Where that row lands in the form, so it can be a door once the
        // card has been placed: the form is built at a placeholder
        // origin and moved later.
        let node_row = form.height().saturating_sub(1);
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        form.hint(match self.unlock_mode {
            UnlockMode::Create if passphrase_supported() => {
                "enter creates a wallet — words plus passphrase are the backup"
            }
            UnlockMode::Create => "enter creates a new wallet — you will be shown its 25 words",
            UnlockMode::Restore if passphrase_supported() => {
                "enter restores · passphrase if the seed uses one · height / date / txid"
            }
            UnlockMode::Restore => {
                "enter restores · ctrl+v pastes 24/25 words · height / date / txid"
            }
            UnlockMode::Open => "↑↓ pick a file · enter opens it with your password · / command",
        });
        let content = form.height();
        // The mark's column needs its ten rows even when the fields are
        // fewer (a create form is eight): a clipped mark is worse than a
        // card with a row of air either side.
        let floor = if logo_w > 0 { LOGO_SM_H + 4 } else { 0 };
        let h = (content + 2).max(floor).min(area.height.min(24));
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let title = match self.unlock_mode {
            UnlockMode::Create => "create wallet",
            UnlockMode::Restore => "restore wallet",
            UnlockMode::Open => "open wallet",
        };
        let inner = card(f, card_area, title);
        let pad = inner.height.saturating_sub(content) / 2;
        form.translate(inner.x, inner.y + pad);
        let (lines, cursor) = form.finish();
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(
                inner.x,
                inner.y + pad,
                form_w,
                inner.height.saturating_sub(pad),
            ),
        );
        // A click on the node row opens the list its `/nodes` hint names:
        // the pointer takes the same path as the command.
        let node_y = inner.y + pad + node_row;
        if node_y < inner.bottom() {
            self.hit(Rect::new(inner.x, node_y, form_w, 1), Hit::NodeList);
        }
        if logo_w > 0 {
            // A hairline between the two columns, so the mark reads as a
            // companion to the form rather than a texture over it.
            let rule: Vec<Line> = (0..inner.height)
                .map(|_| Line::from(Span::styled("│", theme::rule())))
                .collect();
            f.render_widget(
                Paragraph::new(rule),
                Rect::new(inner.x + form_w + 1, inner.y, 1, inner.height),
            );
            let pad = inner.height.saturating_sub(LOGO_SM_H) / 2;
            let x = inner.x + inner.width.saturating_sub(LOGO_SM_W);
            self.draw_mark(
                f,
                Rect::new(x, inner.y + pad, LOGO_SM_W, inner.height - pad),
                false,
            );
        }
        cursor
    }

    /// The node the app is dialling, and what it says about itself. The
    /// locked screen is not cut off from the chain — the title's price
    /// and height are live — so the row answers "which one is it, and is
    /// it alive" rather than listing the nodes that could be picked:
    /// that list is a command away, and its name sits at the row's end.
    pub(super) fn draw_node_row(&self, form: &mut Form) {
        const CMD: &str = "/nodes";
        let d = &self.daemon;
        let field_w = (form.w as usize)
            .saturating_sub(VALUE_X as usize)
            .saturating_sub(CMD.chars().count() + 3)
            .max(4);
        let mut spans = form.lead();
        spans.push(form.label(crate::i18n::tr("node")));
        if d.url.is_empty() {
            let text = format!(
                "{} · {}",
                crate::i18n::tr("not connected"),
                self.network_name()
            );
            spans.push(Span::styled(theme::clip(&text, field_w), theme::muted()));
        } else {
            let (state, st) = self.node_state();
            let height = if d.height > 0 {
                format!(" · {}", theme::num(d.height))
            } else {
                String::new()
            };
            let (probe, probe_st) = match self.node_probe() {
                Some((text, style)) => (format!(" · {text}"), style),
                None => (String::new(), theme::muted()),
            };
            // The name gives way first: the state, the probe and the
            // height are the reason the row is here.
            let room = field_w
                .saturating_sub(
                    3 + state.chars().count() + probe.chars().count() + height.chars().count(),
                )
                .max(4);
            spans.push(Span::styled(
                theme::clip(&self.node_label(), room),
                theme::text(),
            ));
            spans.push(Span::styled(" · ", theme::rule()));
            spans.push(Span::styled(state.to_string(), st));
            spans.push(Span::styled(probe, probe_st));
            spans.push(Span::styled(height, theme::muted()));
        }
        let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
        let pad = (form.w as usize).saturating_sub(used + CMD.chars().count() + 1);
        spans.push(Span::raw(" ".repeat(pad)));
        spans.push(Span::styled(CMD.to_string(), theme::muted()));
        form.rows(spans);
    }

    /// The node the app is talking to, as the picker would name it; a
    /// host typed by hand has no label, so its URL stands in.
    pub(super) fn node_label(&self) -> String {
        let d = &self.daemon;
        nodes::for_network_idx(self.network_idx)
            .iter()
            .find(|r| r.url() == d.url)
            .map(|r| r.label.to_string())
            .unwrap_or_else(|| d.url.clone())
    }

    /// The node in one short word for the chrome.
    ///
    /// The local child shares its default RPC URL with the catalogue's
    /// `localhost` row, so a running child is what makes this `local`;
    /// without one, a hand-entered loopback URL stays `localhost`.
    /// Anything not in the catalogue keeps its host, clipped so a long
    /// onion cannot crowd out `tip` and `scanned`.
    pub(super) fn node_short_label(&self) -> String {
        let d = &self.daemon;
        if d.url.is_empty() {
            return String::new();
        }
        if self.local_running && d.url == local::rpc_url(self.network_name()) {
            return "local".to_string();
        }
        if let Some(row) = nodes::for_network_idx(self.network_idx)
            .iter()
            .find(|r| r.url() == d.url)
        {
            return row.label.to_string();
        }
        let host = d
            .url
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .trim_end_matches('/');
        theme::clip(host, 24)
    }

    /// The measured round trip for the node in use, from the last `r`
    /// test in the node list. A failed probe has no number to offer, and
    /// a probe for another node is that node's speed, not this one's. A
    /// second-long dial is called out: that is the one number that says
    /// a node is slow before a wallet has to live with it.
    pub(super) fn node_probe(&self) -> Option<(String, Style)> {
        let d = &self.daemon;
        self.node_health
            .iter()
            .find(|h| h.url == d.url && h.error.is_empty())
            .map(|h| {
                (
                    ms_text(h.ms),
                    if h.ms >= 1_000 {
                        theme::accent_soft()
                    } else {
                        theme::muted()
                    },
                )
            })
    }

    /// One word for what the daemon is doing, coloured by whether that
    /// is good news. `connected` is the locked screen's word for a tip
    /// with no wallet behind it: nothing is syncing yet.
    pub(super) fn node_state(&self) -> (&'static str, Style) {
        let d = &self.daemon;
        if d.status == ConnStatus::Failed {
            (crate::i18n::tr("offline"), theme::err())
        } else if d.status != ConnStatus::Ready {
            (crate::i18n::tr("connecting"), theme::accent_soft())
        } else if d.tip_stale {
            (crate::i18n::tr("tip stale"), theme::accent_soft())
        } else if !self.unlocked {
            (crate::i18n::tr("connected"), theme::ok())
        } else if d.synced {
            (crate::i18n::tr("synced"), theme::ok())
        } else {
            (crate::i18n::tr("syncing"), theme::accent_soft())
        }
    }
}
