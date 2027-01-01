use super::*;

impl App {
    pub(super) fn draw_node(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let d = &self.daemon;
        // Every network's nodes, the open one first: the tag says which
        // network a host belongs to, because a stagenet host on mainnet
        // would otherwise look like a node that simply is not answering.
        let remotes = self.node_rows();
        let local_shown = self.local_row_shown();
        // The title carries the filter: a one-network list that does not
        // say it is one reads as a catalogue that lost its rows.
        let title = match self.node_net {
            Some(idx) => crate::trf!("nodes · {} only", nodes::name(idx)),
            None => crate::i18n::tr("nodes · every network").to_string(),
        };
        let inner = card(f, area, &title);
        // Six rows is what the card fits at 24 lines: the field, the
        // hairline and the four hint rows. One more and the `r` hint
        // disappears off the bottom on exactly the terminals that need it.
        let rows = Layout::vertical([Constraint::Min(3), Constraint::Length(6)]).split(inner);
        let widths = [
            Constraint::Length(15),
            Constraint::Length(7),
            Constraint::Min(10),
            Constraint::Length(12),
            Constraint::Length(18),
        ];
        let header = Row::new(vec![
            Cell::from(crate::i18n::tr("node")),
            // Like `probe · r`, the column names the key that narrows the
            // list to one network: the filter is invisible otherwise until
            // someone happens to press `n`.
            Cell::from(crate::i18n::tr("net · n")),
            Cell::from(crate::i18n::tr("host")),
            Cell::from(crate::i18n::tr("state")),
            // The column names its own key: the values are empty until
            // one is pressed, and an empty column with no hint reads as
            // a broken feature.
            Cell::from(crate::i18n::tr("probe · r")),
        ])
        .style(theme::muted());
        let mut items: Vec<Row> = remotes
            .iter()
            .map(|(net, r)| {
                let connected =
                    !d.url.is_empty() && d.url == r.url() && d.status != ConnStatus::Failed;
                let (state, st) = if connected {
                    (format!("● {}", crate::i18n::tr("connected")), theme::ok())
                } else if r.onion() {
                    // The host ending in .onion already says it; this says
                    // that the app knows what that means.
                    ("tor".to_string(), theme::accent_soft())
                } else {
                    (String::new(), theme::muted())
                };
                // A probe is per URL, so a stored answer is only shown
                // against the row it was measured for.
                let probe = self.node_health.iter().find(|h| h.url == r.url());
                let (probe_text, probe_st) = match probe {
                    Some(h) if !h.error.is_empty() => (theme::clip(&h.error, 17), theme::err()),
                    Some(h) => (
                        format!("{} · {}", ms_text(h.ms), theme::num(h.height)),
                        theme::text(),
                    ),
                    None if self.node_testing => ("…".to_string(), theme::muted()),
                    None => (String::new(), theme::muted()),
                };
                // This network's rows were the whole list before; the
                // tag says which ones are still a plain connect.
                let (net_text, net_st) = if *net == self.network_idx {
                    (nodes::short_name(*net), theme::muted())
                } else {
                    (nodes::short_name(*net), theme::accent_soft())
                };
                Row::new(vec![
                    Cell::from(r.label),
                    Cell::from(Span::styled(net_text, net_st)),
                    Cell::from(Span::styled(host_text(r.host), theme::muted())),
                    Cell::from(Span::styled(state, st)),
                    Cell::from(Span::styled(probe_text, probe_st)),
                ])
                .style(theme::text())
            })
            .collect();
        // The local node is the last row, after every network's remotes: it
        // runs on this network only. It is a piece of this binary,
        // not a remote host, so instead of a probe it reports how far its
        // own chain has got: the wallet's tip describes whichever node it
        // is dialled to, and a child that is still catching up is not
        // that node yet.
        let local_url = local::rpc_url(self.network_name());
        let local_connected =
            !d.url.is_empty() && d.url == local_url && d.status != ConnStatus::Failed;
        // The child's own target wins when it names one: a node that says
        // what it is syncing towards is a better ruler than a wallet tip that
        // may belong to a remote.
        let target = self
            .local_info
            .as_ref()
            .map(|i| i.target)
            .filter(|t| *t > 0)
            .unwrap_or(d.height);
        let peers = self.local_info.as_ref().and_then(|i| i.peers());
        let (local_state, local_st, local_detail, local_detail_st) = match self.local_tip {
            Some(tip) if self.local_running => {
                // While the wallet is still on a remote, that remote's
                // height is the target the local tip is measured against.
                // Once dialled, both numbers are the same reading.
                if !local_connected && target > tip {
                    (
                        crate::i18n::tr("syncing").to_string(),
                        theme::accent_soft(),
                        format!(
                            "{}% · {}",
                            (tip.saturating_mul(100) / target).min(100),
                            theme::num(tip)
                        ),
                        theme::text(),
                    )
                } else {
                    (
                        if local_connected {
                            format!("● {}", crate::i18n::tr("connected"))
                        } else {
                            crate::i18n::tr("ready").to_string()
                        },
                        theme::ok(),
                        match peers {
                            Some(peers) => format!("{} · {peers}p", theme::num(tip)),
                            // cuprated does not report connections yet; a
                            // height alone beats inventing a peer count.
                            None => theme::num(tip),
                        },
                        theme::text(),
                    )
                }
            }
            // The child is up but its RPC has not answered yet, so there
            // is no height to quote — not even a stale one. A read that came
            // back with an error is quoted from here to `/local`, because a
            // row stuck on "starting" says nothing about what is wrong.
            _ if self.local_running => {
                let (detail, detail_st) = match &self.local_error {
                    Some(e) => (theme::clip(e, 17), theme::err()),
                    None => ("cuprate".to_string(), theme::muted()),
                };
                let (state, st) = if local_connected {
                    (format!("● {}", crate::i18n::tr("connected")), theme::ok())
                } else {
                    (
                        crate::i18n::tr("starting").to_string(),
                        theme::accent_soft(),
                    )
                };
                (state, st, detail, detail_st)
            }
            _ => (
                crate::i18n::tr("on demand").to_string(),
                theme::accent_soft(),
                "cuprate".to_string(),
                theme::muted(),
            ),
        };
        if local_shown {
            items.push(
                Row::new(vec![
                    Cell::from("local"),
                    Cell::from(Span::styled(
                        nodes::short_name(self.network_idx),
                        theme::muted(),
                    )),
                    Cell::from(Span::styled(
                        local_url.trim_start_matches("http://"),
                        theme::muted(),
                    )),
                    Cell::from(Span::styled(local_state, local_st)),
                    Cell::from(Span::styled(local_detail, local_detail_st)),
                ])
                .style(theme::text()),
            );
        }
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
        let choices = remotes.len() + usize::from(local_shown);
        state.select(Some(self.node_sel.min(choices.saturating_sub(1))));
        let table_area = Rect::new(
            rows[0].x + theme::GUTTER,
            rows[0].y,
            rows[0].width.saturating_sub(theme::GUTTER),
            rows[0].height,
        );
        f.render_stateful_widget(table, table_area, &mut state);
        render_scrollbar(f, table_area, choices, self.node_sel);
        // The header takes the first line, then one line per node from
        // whichever row the table scrolled to.
        let offset = state.offset();
        let visible = table_area.height.saturating_sub(1) as usize;
        for r in 0..visible {
            let i = offset + r;
            if i >= choices {
                break;
            }
            self.hit(
                Rect::new(
                    table_area.x,
                    table_area.y + 1 + r as u16,
                    table_area.width,
                    1,
                ),
                Hit::Node(i),
            );
        }

        let mut form = Form::new(rows[1]);
        form.set_focus(self.focus);
        form.field(
            crate::i18n::tr("custom host"),
            Focus::NodeUrl,
            &self.node_url,
            false,
        );
        form.hairline();
        if d.url.is_empty() {
            form.dim(&format!(
                "{} · {}",
                crate::i18n::tr("not connected"),
                self.network_name()
            ));
        } else {
            form.dim(&format!(
                "{}{} · {} · height {} · scanned {} · {}",
                if tor::is_onion(&d.url) {
                    "via tor · "
                } else {
                    ""
                },
                d.mode_label(),
                d.url,
                theme::num(d.height),
                theme::num(d.scanned),
                if d.status == ConnStatus::Failed {
                    crate::i18n::tr("offline")
                } else if d.tip_stale {
                    crate::i18n::tr("tip stale")
                } else if d.synced {
                    crate::i18n::tr("synced")
                } else {
                    crate::i18n::tr("syncing")
                }
            ));
            if d.partial {
                form.dim(crate::i18n::tr(
                    "balance provisional — older history still scanning",
                ));
            }
        }
        // A proxy that is not listening is local, so the daemon error is
        // a plain refuse and every onion row looks just as dead. Say which
        // piece is missing here, with the address it was looked for on;
        // the signal is the shortened dial error already on screen.
        let tor_down = self.tor != tor::Mode::Off
            && (self.daemon.error == tor::NOT_RUNNING
                || self.node_health.iter().any(|h| h.error == tor::NOT_RUNNING));
        if tor_down {
            form.raw(
                &format!(
                    "{} — nothing listening on socks {}",
                    tor::NOT_RUNNING,
                    tor::socks_addr()
                ),
                theme::err(),
            );
        } else {
            form.dim(&self.tor_state.line(self.tor, &tor::socks_addr()));
        }
        form.dim(if self.node_testing {
            crate::i18n::tr("testing every listed node…")
        } else {
            crate::i18n::tr("n nets · r re-tests · enter connects · other nets switch when locked")
        });
        form.dim(crate::i18n::tr(
            "or pick local — run cuprate here (stagenet first, mainnet is ~200GB)",
        ));
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), rows[1]);
        cursor
    }

    // --- node settings ----------------------------------------------------

    /// Open the config file as a list. A file that cannot be parsed is
    /// reported instead of shown as an empty card: an edit has to be based
    /// on what the node will actually read.
    pub fn open_node_opts(&mut self) {
        match local::settings() {
            Ok(rows) => {
                self.node_opts = Some(NodeOpts {
                    rows,
                    sel: 0,
                    edit: None,
                    error: None,
                });
            }
            Err(e) => self.note(Severity::Err, format!("node settings: {e}")),
        }
    }

    pub fn close_node_opts(&mut self) {
        self.node_opts = None;
    }

    /// Arrows move the highlight; an edit in progress is abandoned rather
    /// than carried to a different key.
    pub fn opts_move(&mut self, delta: i32) {
        let Some(opts) = &mut self.node_opts else {
            return;
        };
        if opts.rows.is_empty() || opts.edit.is_some() {
            return;
        }
        let last = opts.rows.len() - 1;
        opts.sel = (opts.sel as i32 + delta).clamp(0, last as i32) as usize;
        opts.error = None;
    }

    /// Enter on a row starts editing its value. The buffer begins as the
    /// current value so a small change does not mean retyping it.
    pub fn opts_start_edit(&mut self) {
        let Some(opts) = &mut self.node_opts else {
            return;
        };
        let Some(row) = opts.rows.get(opts.sel) else {
            return;
        };
        opts.edit = Some(row.value.clone());
        opts.error = None;
    }

    pub fn opts_cancel_edit(&mut self) {
        if let Some(opts) = &mut self.node_opts {
            opts.edit = None;
            opts.error = None;
        }
    }

    pub fn opts_type(&mut self, c: char) {
        if let Some(opts) = &mut self.node_opts {
            if let Some(buf) = &mut opts.edit {
                if buf.chars().count() < 256 {
                    buf.push(c);
                }
            }
        }
    }

    pub fn opts_backspace(&mut self) {
        if let Some(opts) = &mut self.node_opts {
            if let Some(buf) = &mut opts.edit {
                buf.pop();
            }
        }
    }

    /// Write the typed value into the file. `toml_edit` keeps the comments
    /// and the rest of the file byte-for-byte, which matters here: the file
    /// ships documented, and an edit must not shred the docs around it.
    pub fn opts_commit(&mut self) {
        let Some(opts) = &mut self.node_opts else {
            return;
        };
        let Some(buf) = opts.edit.clone() else {
            return;
        };
        let Some(key) = opts.rows.get(opts.sel).map(|r| r.key.clone()) else {
            return;
        };
        let outcome = local::set_setting(&key, &buf);
        match outcome {
            Ok(()) => {
                // Reload so the row shows what was actually written (TOML
                // normalises some values) and keep the cursor where it was.
                let keep = opts.sel;
                if let Ok(rows) = local::settings() {
                    if !rows.is_empty() {
                        opts.sel = keep.min(rows.len() - 1);
                    }
                    opts.rows = rows;
                }
                opts.edit = None;
                opts.error = None;
                self.note(
                    Severity::Ok,
                    format!("{key} saved — start the node to apply it"),
                );
            }
            Err(e) => opts.error = Some(e),
        }
    }
}
