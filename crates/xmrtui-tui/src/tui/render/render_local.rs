use super::*;

impl App {
    /// `/local`: the Cuprate child this binary runs, on its own screen.
    ///
    /// The Node pane gives it one row, which is enough to pick it and not
    /// enough to watch it. A first mainnet sync is days of blocks, so the
    /// height, the target, the peers, the paths, the steps from its log and —
    /// when nothing answers — the reason all have somewhere to go here
    /// instead of an 18-column probe cell.
    pub(super) fn draw_local(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let inner = card(f, area, crate::i18n::tr("local node"));
        let mut form = Form::new(inner);
        let url = local::rpc_url(self.network_name());
        let connected = self.daemon.url == url && self.daemon.status != ConnStatus::Failed;
        let info = self.local_info.as_ref();
        // The wallet's tip is the target while the child is still being
        // caught up on a remote; once dialled, the two are one reading. A
        // node that says what it is syncing towards wins when it says it.
        let target = info
            .map(|i| i.target)
            .filter(|t| *t > 0)
            .unwrap_or(self.daemon.height);
        form.kv(crate::i18n::tr("rpc"), &url, theme::text());
        form.kv(
            crate::i18n::tr("network"),
            self.network_name(),
            theme::accent_bold(),
        );
        // The polled state, not a stat: whether the unit is installed, and
        // whether systemd has it running right now.
        let service = self.local_service;
        form.kv(
            crate::i18n::tr("service"),
            match (service.installed, service.active, service.enabled) {
                (false, _, _) => crate::i18n::tr("not installed — s installs it"),
                (true, true, _) => crate::i18n::tr("running — s reports it"),
                (true, false, true) => crate::i18n::tr("enabled, stopped — s reports it"),
                (true, false, false) => crate::i18n::tr("installed, disabled — s reports it"),
            },
            if service.active {
                theme::ok()
            } else if service.installed {
                theme::accent_soft()
            } else {
                theme::muted()
            },
        );
        if !self.bootstrap_status.is_empty() || self.bootstrap_ticket.is_some() {
            let status_style = if self.bootstrap_ticket.is_some() {
                theme::ok()
            } else {
                theme::accent_soft()
            };
            form.kv("bootstrap", &self.bootstrap_status, status_style);
            if let Some(ticket) = &self.bootstrap_ticket {
                form.kv("ticket", ticket, theme::text());
            }
        }
        if self.local_running {
            let (state, st) = match (info, self.local_tip) {
                (Some(i), _) if i.busy || i.height < target => {
                    (crate::i18n::tr("syncing"), theme::accent_soft())
                }
                (Some(i), _) if i.synced => (crate::i18n::tr("synced"), theme::ok()),
                (Some(_), _) => (crate::i18n::tr("up"), theme::ok()),
                (None, Some(_)) if connected => (crate::i18n::tr("connected"), theme::ok()),
                (None, Some(_)) => (crate::i18n::tr("ready"), theme::ok()),
                (None, None) if connected => (crate::i18n::tr("connected"), theme::ok()),
                (None, None) => (crate::i18n::tr("starting"), theme::accent_soft()),
            };
            // Peers are the difference between "working" and "waiting for a
            // peer": a node with a height but nothing connected is stuck.
            // cuprated reports them as placeholders for now, and a number it
            // did not measure is worse than saying so.
            let peers = info.and_then(|i| i.peers());
            let peer_text = match peers {
                Some(1) => crate::i18n::tr("1 peer").to_string(),
                Some(peers) => crate::trf!("{} peers", peers),
                None => crate::i18n::tr("peers unknown").to_string(),
            };
            form.kv(
                crate::i18n::tr("state"),
                &format!("{state} · {peer_text}"),
                st,
            );
            if info.is_some_and(|i| i.peers().is_none()) {
                form.dim(crate::i18n::tr(
                    "cuprated does not count peers yet — see the log below",
                ));
            }
            if let Some(tip) = self.local_tip {
                match tip.checked_mul(100).and_then(|p| p.checked_div(target)) {
                    Some(pct) => {
                        self.local_bar(&mut form, pct.min(100), inner);
                        form.kv(
                            crate::i18n::tr("height"),
                            &crate::trf!("{} of {}", theme::num(tip), theme::num(target)),
                            theme::text(),
                        );
                    }
                    // No target known: a height on its own is still worth
                    // saying, but a percentage of nothing is not.
                    None => form.kv(crate::i18n::tr("height"), &theme::num(tip), theme::text()),
                }
            } else if let Some(err) = &self.local_error {
                // A node whose RPC answers nothing is not still starting: say
                // what came back, because that is what is being fixed.
                form.note(Severity::Err, &format!("rpc: {err}"));
            } else {
                form.dim(crate::i18n::tr("its rpc has not given a height yet"));
            }
            if self.local_rate > 0.0 {
                form.kv(
                    crate::i18n::tr("rate"),
                    &format!("{:.1} blocks/s", self.local_rate),
                    theme::text(),
                );
            }
            if let Some(i) = info {
                if i.db_bytes > 0 {
                    form.kv(
                        crate::i18n::tr("disk"),
                        &size_text(i.db_bytes),
                        theme::muted(),
                    );
                }
                if i.tx_pool > 0 {
                    form.kv("tx pool", &theme::num(i.tx_pool), theme::muted());
                }
                if !i.version.is_empty() {
                    form.kv(crate::i18n::tr("version"), &i.version, theme::muted());
                }
            }
            if let Some(up) = self.local_up {
                form.kv("up", &eta_text(up), theme::muted());
            }
            form.kv(
                crate::i18n::tr("wallet"),
                if connected {
                    crate::i18n::tr("on this node")
                } else {
                    crate::i18n::tr("elsewhere — this one syncs anyway")
                },
                if connected {
                    theme::ok()
                } else {
                    theme::muted()
                },
            );
            // What it is doing, step by step, from its own log. The pane is
            // the only place a running child is visible, so the steps that
            // only exist as log lines belong here too.
            // Two rows of heading, then the data and log paths below: the
            // tail has to leave room for both or the paths fall off the card.
            let used = form.lines.len() as u16;
            let room = inner.height.saturating_sub(used + 5) as usize;
            if room > 0 {
                form.hairline();
                form.heading(crate::i18n::tr("steps"));
                let show = room.min(self.local_log.len());
                for line in &self.local_log[self.local_log.len() - show..] {
                    let style = if line.starts_with("ERROR") || line.contains("ERROR") {
                        theme::err()
                    } else if line.starts_with("WARN") {
                        theme::accent_soft()
                    } else {
                        theme::muted()
                    };
                    form.raw(
                        &theme::clip(line, inner.width.saturating_sub(4) as usize),
                        style,
                    );
                }
                if show == 0 {
                    form.dim(crate::i18n::tr("nothing logged yet"));
                }
            }
        } else {
            form.kv(
                crate::i18n::tr("state"),
                crate::i18n::tr("stopped"),
                theme::muted(),
            );
            form.dim(crate::i18n::tr(
                "enter starts cuprate here, as a child of this process",
            ));
            form.dim(crate::i18n::tr(
                "the wallet keeps its node until this one catches up (stagenet first)",
            ));
        }
        form.hairline();
        form.kv(
            crate::i18n::tr("data"),
            &local::data_dir().display().to_string(),
            theme::muted(),
        );
        // A node under systemd writes its tracing next to the chain data and
        // leaves the redirected stdout log to whoever ran it as a child.
        let log_path = if self.local_service_active && !self.local_child {
            local::node_log_dir(&self.network_name().to_lowercase())
        } else {
            local::log_path(&self.network_name().to_lowercase())
        };
        form.kv(
            crate::i18n::tr("log"),
            &log_path.display().to_string(),
            theme::muted(),
        );
        let ban_rules = local::ban_list_count();
        form.kv(
            crate::i18n::tr("ban list"),
            &format!("{ban_rules} rules · {}", local::ban_list_path().display()),
            theme::muted(),
        );
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cursor
    }

    /// Solo mining: the template under search, the hashrate, and what
    /// this run has found, on one screen instead of a footnote.
    ///
    /// Everything here is a measurement the miner loop published, never
    /// a guess: the height and difficulty come from the daemon's own
    /// template, the hashrate from the workers' counters, and a stopped
    /// run says why instead of pretending to still be searching.
    pub(super) fn draw_miner(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let inner = card(f, area, crate::i18n::t("card.miner"));
        let mut form = Form::new(inner);
        form.kv(
            crate::i18n::tr("state"),
            if self.miner_running {
                crate::i18n::tr("mining")
            } else {
                crate::i18n::tr("stopped")
            },
            if self.miner_running {
                theme::ok()
            } else {
                theme::muted()
            },
        );
        if !self.miner_phase.is_empty() {
            form.kv(
                crate::i18n::tr("phase"),
                &self.miner_phase,
                theme::accent_soft(),
            );
        }
        // The primary address the coinbase actually pays (monerod's template
        // call requires a standard address, never a subaddress).
        let addr = self.addr(&self.view.address);
        form.kv(
            crate::i18n::tr("payout"),
            if self.view.address.is_empty() {
                "—"
            } else {
                &addr
            },
            theme::muted(),
        );
        if let Some(pool) = self.miner_pool.as_deref() {
            let label = POPULAR_POOLS
                .iter()
                .find(|(_, addr)| *addr == pool)
                .map(|(name, _)| format!("{name} ({pool})"))
                .unwrap_or_else(|| pool.to_string());
            form.kv(
                crate::i18n::t("field.mode"),
                &format!("pool · {label}"),
                theme::accent_soft(),
            );
        } else {
            form.kv(
                crate::i18n::t("field.mode"),
                &format!(
                    "solo · {}",
                    if self.daemon.url.is_empty() {
                        "not connected"
                    } else {
                        &self.daemon.url
                    }
                ),
                theme::text(),
            );
        }
        if self.miner_threads > 0 {
            form.kv(
                crate::i18n::t("field.threads"),
                &theme::num(self.miner_threads as u64),
                theme::text(),
            );
        }
        form.kv(crate::i18n::t("field.dev_fee"), "1%", theme::accent_soft());
        if self.miner_running && self.miner_threads > 0 {
            form.kv(
                crate::i18n::t("field.workers"),
                &format!("{} of {}", self.miner_workers_alive, self.miner_threads),
                theme::text(),
            );
        }
        if let Some(height) = self.miner_height {
            form.kv(
                crate::i18n::t("field.height"),
                &theme::num(height),
                theme::text(),
            );
        }
        if self.miner_difficulty > 0 {
            // Full wide difficulty, not a u64 truncation: a difficulty
            // past 2^64 still prints whole.
            let d = if self.miner_difficulty <= u64::MAX as u128 {
                theme::num(self.miner_difficulty as u64)
            } else {
                self.miner_difficulty.to_string()
            };
            form.kv(crate::i18n::t("field.difficulty"), &d, theme::text());
        }
        if self.miner_reward > 0 {
            form.kv(
                crate::i18n::t("field.reward"),
                &format!("{} XMR", format_xmr_short(self.miner_reward)),
                theme::muted(),
            );
        }
        if self.miner_seed_height > 0 {
            let short: String = self.miner_seed_hash[..8]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            form.kv(
                crate::i18n::tr("seed"),
                &format!("{} · {}", theme::num(self.miner_seed_height), short),
                theme::muted(),
            );
        }
        if self.miner_prev_hash != [0; 32] {
            let short: String = self.miner_prev_hash[..8]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            form.kv(crate::i18n::tr("prev"), &short, theme::muted());
        }
        if self.miner_reserved_offset > 0 {
            form.kv(
                crate::i18n::tr("reserved"),
                &theme::num(self.miner_reserved_offset),
                theme::muted(),
            );
        }
        if self.miner_running {
            form.kv(
                crate::i18n::tr("hashrate"),
                &format!("{} H/s", theme::num(self.miner_hashrate.round() as u64)),
                theme::accent_bold(),
            );
            if self.miner_threads > 0 && self.miner_hashrate > 0.0 {
                let per = (self.miner_hashrate / self.miner_threads as f64).round();
                form.kv(
                    crate::i18n::tr("per thread"),
                    &format!("{} H/s", theme::num(per as u64)),
                    theme::muted(),
                );
            }
            if self.miner_hashrate > 0.0 && self.miner_difficulty > 0 {
                // Expected hashes to a block is the difficulty itself,
                // so at this rate the wait is difficulty / hashrate.
                // Clamped: a duration past ~1000 years is a lie either way.
                let secs =
                    (self.miner_difficulty as f64 / self.miner_hashrate).min(31_536_000_000.0);
                if secs.is_finite() && secs > 0.0 {
                    form.kv(
                        crate::i18n::tr("expected"),
                        &format!("~ {}", eta_text(Duration::from_secs(secs as u64))),
                        theme::muted(),
                    );
                }
            }
            form.kv(
                crate::i18n::tr("hashes"),
                &theme::num(self.miner_hashes),
                theme::muted(),
            );
            form.kv(
                crate::i18n::tr("total hashes"),
                &theme::num(self.miner_total_hashes),
                theme::muted(),
            );
        }
        if !self.miner_elapsed.is_zero() {
            form.kv(
                crate::i18n::tr("elapsed"),
                &eta_text(self.miner_elapsed),
                theme::muted(),
            );
        }
        if !self.miner_template_elapsed.is_zero() {
            form.kv(
                crate::i18n::tr("template"),
                &eta_text(self.miner_template_elapsed),
                theme::muted(),
            );
        }
        if self.miner_templates > 0 {
            form.kv(
                crate::i18n::tr("templates"),
                &theme::num(self.miner_templates),
                theme::muted(),
            );
        }
        if self.miner_found > 0 {
            form.kv(
                crate::i18n::tr("found"),
                &format!(
                    "{} block{}",
                    self.miner_found,
                    if self.miner_found == 1 { "" } else { "s" }
                ),
                theme::ok(),
            );
        }
        if self.miner_rejected > 0 {
            form.kv(
                crate::i18n::tr("rejected"),
                &theme::num(self.miner_rejected),
                theme::err(),
            );
        }
        if let Some(id) = &self.miner_last_block {
            if !id.is_empty() {
                let short: String = id.chars().take(16).collect();
                let dots = if id.chars().count() > 16 { "…" } else { "" };
                form.kv(
                    crate::i18n::tr("last block"),
                    &format!("{short}{dots}"),
                    theme::ok(),
                );
            }
        }
        if let Some(err) = &self.miner_error {
            form.note(Severity::Err, err);
        }
        if !self.miner_running {
            form.dim(crate::i18n::tr(
                "enter starts the search against the connected daemon",
            ));
            form.dim(crate::i18n::tr(
                "a public node may refuse mining rpcs — use your own with /local",
            ));
            if self.miner_threads == 0 {
                form.dim("thread count defaults to every core but two — /miner N overrides");
            }
        }
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cursor
    }

    /// `/local` → `o`: the node's config file, one setting per row.
    ///
    /// Every leaf in `cuprate.toml` is here, not a curated handful: an option
    /// this UI has never heard of is still a row, because the node reads the
    /// file. Enter edits the value in place; the file keeps its comments.
    pub(super) fn draw_node_opts(&self, f: &mut Frame, area: Rect) {
        let Some(opts) = &self.node_opts else {
            return;
        };
        let w = area.width.saturating_sub(4).clamp(40, 96).min(area.width);
        let h = area.height.saturating_sub(2).clamp(7, 22).min(area.height);
        if area.width < 30 || area.height < 7 {
            return;
        }
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, rect, crate::i18n::tr("node settings"));
        let mut form = Form::new(inner);
        // Below the list: a blank, the hint (or the edit line and its
        // error), a hairline, the file path and the apply note. The list
        // gets what is left, so none of those is pushed off the card.
        let edit_rows = u16::from(opts.edit.is_some());
        let list_rows = inner.height.saturating_sub(5 + edit_rows) as usize;
        let mut top = opts.sel.saturating_sub(list_rows.saturating_sub(1));
        if opts.sel < top {
            top = opts.sel;
        }
        let key_w = ((inner.width as usize) * 45 / 100).clamp(18, 42);
        let shown = opts.rows.iter().enumerate().skip(top).take(list_rows);
        for (i, row) in shown {
            let mut spans = form.lead();
            let mut key = theme::clip(&row.key, key_w);
            key.push_str(&" ".repeat(key_w.saturating_sub(key.chars().count())));
            let style = if i == opts.sel {
                theme::accent_bold()
            } else {
                theme::muted()
            };
            spans.push(Span::styled(key, style));
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                theme::clip(
                    &row.value,
                    inner.width.saturating_sub(key_w as u16 + 6) as usize,
                ),
                if i == opts.sel {
                    theme::text()
                } else {
                    theme::rule()
                },
            ));
            form.rows(spans);
        }
        if opts.rows.is_empty() {
            form.dim("the config file has no settings to show");
        }
        form.blank();
        if let Some(buf) = &opts.edit {
            let label = opts
                .rows
                .get(opts.sel)
                .map(|r| theme::clip(&r.key, 24))
                .unwrap_or_default();
            form.kv(&label, buf, theme::text());
        }
        match &opts.error {
            Some(err) => form.note(Severity::Err, err),
            None if opts.edit.is_some() => {
                form.dim(crate::i18n::tr("enter saves the value · esc cancels"))
            }
            None => form.keys(&[
                ("↑↓", crate::i18n::tr("pick")),
                ("enter", crate::i18n::tr("edit")),
                ("esc", crate::i18n::tr("close")),
            ]),
        }
        form.hairline();
        form.kv(
            crate::i18n::tr("file"),
            &local::config_path().display().to_string(),
            theme::muted(),
        );
        form.dim(if self.local_running {
            "stop the node (x) and start it again to apply a change"
        } else {
            "enter on /local starts it with these values"
        });
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        let _ = cursor;
    }

    /// One bar row for `/local`: the child's height against the target, so a
    /// percentage is seen as distance travelled rather than a number.
    pub(super) fn local_bar(&self, form: &mut Form, pct: u64, inner: Rect) {
        let room = (inner.width as usize)
            .saturating_sub(theme::GUTTER as usize + 2 + theme::LABEL_W as usize);
        let bar_w = room.saturating_sub(12).clamp(8, 32);
        let filled = (pct as usize * bar_w / 100).min(bar_w);
        let mut spans = form.lead();
        spans.push(form.label("chain"));
        spans.push(Span::styled("█".repeat(filled), theme::accent()));
        spans.push(Span::styled("░".repeat(bar_w - filled), theme::rule()));
        spans.push(Span::styled(format!(" {pct}%"), theme::text()));
        form.rows(spans);
    }
}
