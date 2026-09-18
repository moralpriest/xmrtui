use std::time::{Duration, Instant};

use ratatui::{
    prelude::*,
    style::{Color, Modifier, Style},
    widgets::*,
};

use ratatui_image::{protocol::Protocol, Image as RatImage};

use crate::{
    cmd,
    daemon::DaemonState,
    swap::{SwapState, FEE_NOTE},
    wallet::format_xmr_short,
};

// ponytail: theme as consts, no theming engine until someone asks for light mode.
pub const ORANGE: Color = Color::Rgb(0xFF, 0x66, 0x00);
pub const BG: Color = Color::Rgb(0x1A, 0x1B, 0x1E);
pub const SURFACE: Color = Color::Rgb(0x25, 0x26, 0x2B);
pub const TEXT: Color = Color::Rgb(0xE8, 0xE6, 0xE3);
pub const DIM: Color = Color::Rgb(0x8A, 0x8B, 0x93);
pub const GREEN: Color = Color::Rgb(0x4A, 0xD0, 0x8A);
pub const RED: Color = Color::Rgb(0xE0, 0x55, 0x55);

const TOAST_SECS: u64 = 6;
const MENU_MAX: usize = 8;

/// Official circled-M, block-art fallback when no graphics protocol
/// (ssh, tmux without passthrough, tiny terminals).
const ASCII_LOGO: &[&str] = &[
    "     ▄▄▄▄▄▄▄     ",
    "   ▄▀       ▀▄   ",
    "  █  █     █  █  ",
    "  █  ██   ██  █  ",
    "  █  █ █ █ █  █  ",
    "  █  █  █  █  █  ",
    "   ▀▄       ▄▀   ",
    "     ▀▀▀▀▀▀▀     ",
];

/// Cell size the startup picker encodes the logo for.
pub const LOGO_W: u16 = 22;
pub const LOGO_H: u16 = 10;

/// Snapshot of wallet state for rendering (updated by the worker).
#[derive(Default, Clone)]
pub struct WalletView {
    pub loaded: bool,
    pub address: String,
    pub balance: u64,
    pub unlocked: u64,
    pub scanned: u64,
    pub tip: u64,
    pub history: Vec<HistoryRow>,
}

#[derive(Clone)]
pub struct HistoryRow {
    pub kind: char, // '+' in, '-' out
    pub height: u64,
    pub amount: u64,
    pub tx_hash: String,
    pub label: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UnlockMode {
    Create,
    Restore,
    Open,
}

impl UnlockMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Create => "create new",
            Self::Restore => "restore (25 words or spend:view hex)",
            Self::Open => "open file",
        }
    }
}

/// Which overlay owns the keyboard (fields). None = the `/` prompt owns it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    Send,
    Receive,
    Swap,
    Node,
}

/// Which single-line input inside the unlock screen / overlay is focused.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    // unlock
    UName,
    UPassword,
    USeed,
    UHeight,
    UDaemon,
    // send overlay
    SAddr,
    SAmount,
    // swap overlay
    SwFrom,
    SwTo,
    SwAmount,
    SwPayout,
    // node overlay
    NodeUrl,
}

pub struct SendConfirm {
    pub dest: String,
    pub amount: u64,
    pub inputs_sum: u64,
    pub n_inputs: usize,
}

pub struct App {
    pub unlocked: bool,
    pub should_quit: bool,
    pub unlock_mode: UnlockMode,
    pub focus: Option<Focus>,
    pub overlay: Option<Overlay>,
    // `/` prompt (owns keyboard when no field is focused)
    pub prompt: String,
    pub menu_sel: usize,
    // unlock buffers
    pub u_name: String,
    pub u_password: String,
    pub u_seed: String,
    pub u_height: String,
    pub u_daemon: String,
    pub network_idx: usize,
    pub unlock_msg: String,
    // send buffers
    pub s_addr: String,
    pub s_amount: String,
    pub send_confirm: Option<SendConfirm>,
    pub send_msg: String,
    // swap
    pub swap: SwapState,
    pub quote_sel: usize,
    // node
    pub node_url: String,
    pub node_sel: usize,
    pub daemon: DaemonState,
    /// Rendered XMR logo (kitty/sixel/iterm2/halfblocks). None = ASCII.
    pub logo: Option<Protocol>,
    // live view
    pub view: WalletView,
    pub notice: String,
    notice_at: Option<Instant>,
    last_notice: String,
    pub swap_paid_for: Option<String>,
    /// Fresh seed shown once after creation. Enter acknowledges.
    pub pending_backup: Option<String>,
}

impl App {
    pub fn new() -> Self {
        Self {
            unlocked: false,
            should_quit: false,
            unlock_mode: UnlockMode::Create,
            focus: None,
            overlay: None,
            prompt: String::new(),
            menu_sel: 0,
            u_name: "main".to_string(),
            u_password: String::new(),
            u_seed: String::new(),
            u_height: String::new(),
            u_daemon: "http://127.0.0.1:18081".to_string(),
            network_idx: 0,
            unlock_msg: String::new(),
            s_addr: String::new(),
            s_amount: String::new(),
            send_confirm: None,
            send_msg: String::new(),
            swap: SwapState {
                from: "btc".to_string(),
                to: "xmr".to_string(),
                ..Default::default()
            },
            quote_sel: 0,
            node_url: "http://127.0.0.1:18081".to_string(),
            node_sel: 0,
            daemon: DaemonState::default(),
            logo: None,
            view: WalletView::default(),
            notice: String::new(),
            notice_at: None,
            last_notice: String::new(),
            swap_paid_for: None,
            pending_backup: None,
        }
    }

    pub fn network_name(&self) -> &'static str {
        ["Mainnet", "Stagenet", "Testnet"][self.network_idx]
    }

    /// Toast with auto-expiry. Called by refresh_view on change.
    pub fn sync_notice(&mut self, msg: &str) {
        if msg != self.last_notice {
            self.last_notice = msg.to_string();
            self.notice = msg.to_string();
            self.notice_at = if msg.is_empty() {
                None
            } else {
                Some(Instant::now())
            };
        }
    }

    /// Immediate toast (bypasses the shared-notice channel).
    pub fn toast_now(&mut self, msg: &str) {
        self.notice = msg.to_string();
        self.notice_at = Some(Instant::now());
    }

    pub fn toast_line(&self) -> Line<'_> {
        let show = self
            .notice_at
            .map(|t| t.elapsed() < Duration::from_secs(TOAST_SECS))
            .unwrap_or(false);
        if show && !self.notice.is_empty() {
            Line::styled(format!("  {}", self.notice), Style::default().fg(ORANGE))
        } else {
            Line::raw("")
        }
    }

    // -- fields ------------------------------------------------------
    fn buf_mut(&mut self, f: Focus) -> Option<&mut String> {
        Some(match f {
            Focus::UName => &mut self.u_name,
            Focus::UPassword => &mut self.u_password,
            Focus::USeed => &mut self.u_seed,
            Focus::UHeight => &mut self.u_height,
            Focus::UDaemon => &mut self.u_daemon,
            Focus::SAddr => &mut self.s_addr,
            Focus::SAmount => &mut self.s_amount,
            Focus::SwFrom => &mut self.swap.from,
            Focus::SwTo => &mut self.swap.to,
            Focus::SwAmount => &mut self.swap.amount,
            Focus::SwPayout => &mut self.swap.payout_addr,
            Focus::NodeUrl => &mut self.node_url,
        })
    }

    fn focus_list(&self) -> Vec<Focus> {
        // The visible surface owns Tab: an open overlay's fields win even
        // on the unlock screen, else Tab types into a hidden form.
        if let Some(o) = self.overlay {
            return match o {
                Overlay::Send => vec![Focus::SAddr, Focus::SAmount],
                Overlay::Swap => {
                    vec![Focus::SwFrom, Focus::SwTo, Focus::SwAmount, Focus::SwPayout]
                }
                Overlay::Node => vec![Focus::NodeUrl],
                Overlay::Receive => vec![],
            };
        }
        if !self.unlocked {
            return match self.unlock_mode {
                UnlockMode::Create => vec![Focus::UName, Focus::UPassword, Focus::UDaemon],
                UnlockMode::Restore => vec![
                    Focus::UName,
                    Focus::UPassword,
                    Focus::USeed,
                    Focus::UHeight,
                    Focus::UDaemon,
                ],
                UnlockMode::Open => vec![Focus::UName, Focus::UPassword, Focus::UDaemon],
            };
        }
        vec![]
    }

    pub fn cycle_focus(&mut self) {
        let list = self.focus_list();
        if list.is_empty() {
            return;
        }
        self.focus = Some(match self.focus {
            Some(f) => {
                let i = list.iter().position(|&x| x == f).unwrap_or(0);
                list[(i + 1) % list.len()]
            }
            None => list[0],
        });
    }

    /// Focus the first field of the current surface (used after /create
    /// /restore /open so typing lands in the form, not the `/` prompt).
    pub fn focus_first(&mut self) {
        self.focus = self.focus_list().first().copied();
    }

    pub fn type_char(&mut self, c: char) {
        if let Some(f) = self.focus {
            if let Some(b) = self.buf_mut(f) {
                b.push(c);
            }
        }
    }

    pub fn backspace(&mut self) {
        if let Some(f) = self.focus {
            if let Some(b) = self.buf_mut(f) {
                b.pop();
            }
        }
    }

    // -- menu ----------------------------------------------------------
    pub fn menu_open(&self) -> bool {
        self.overlay.is_none() && self.prompt.starts_with('/')
    }

    pub fn menu_matches(&self) -> Vec<&cmd::MenuItem> {
        let q = self.prompt.strip_prefix('/').unwrap_or("").trim();
        cmd::filter_menu(q, self.unlocked)
    }

    pub fn menu_move(&mut self, delta: i32) {
        let n = self.menu_matches().len().min(MENU_MAX);
        if n == 0 {
            self.menu_sel = 0;
            return;
        }
        self.menu_sel = (self.menu_sel as i32 + delta).rem_euclid(n as i32) as usize;
    }

    // -- rendering ------------------------------------------------------
    pub fn draw(&self, f: &mut Frame) {
        let area = f.area();
        f.render_widget(Block::default().style(Style::default().bg(BG)), area);
        let menu_n = if self.menu_open() {
            self.menu_matches().len().min(MENU_MAX) as u16
        } else {
            0
        };
        // Bottom strip is sacred: menu + prompt render on every screen,
        // so `/` is always discoverable (even on unlock).
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(0),
                Constraint::Length(menu_n),
                Constraint::Length(1),
            ])
            .split(area);
        let (body, menu_area, prompt_area) = (chunks[0], chunks[1], chunks[2]);
        // Full repaint every frame: stale cells keep ghosts alive — plain
        // text AND kitty placeholders (ratatui-image has no delete API,
        // so an unpainted cell keeps showing a dead image).
        f.render_widget(Clear, body);
        if !self.unlocked {
            // One panel at a time: the node picker replaces the unlock
            // form instead of stacking a second frame over it.
            if self.overlay != Some(Overlay::Node) {
                self.draw_unlock(f, body);
            }
        } else if self.pending_backup.is_some() {
            self.draw_backup(f, body);
        } else {
            let main = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(4),
                    Constraint::Min(0),
                    Constraint::Length(1),
                ])
                .split(body);
            self.draw_header(f, main[0]);
            self.draw_history(f, main[1]);
            f.render_widget(Paragraph::new(self.toast_line()), main[2]);
        }
        if menu_n > 0 {
            self.draw_menu(f, menu_area);
        }
        self.draw_prompt(f, prompt_area);
        // Overlays stay inside the body so they never cover the strip.
        // The node picker also paints on the unlock screen — otherwise
        // there'd be no way to leave localhost before opening a wallet.
        if let Some(o) = self.overlay {
            if self.pending_backup.is_none() && (self.unlocked || o == Overlay::Node) {
                self.draw_overlay(f, body, o);
            }
        }
    }

    fn panel(&self, title: &str) -> Block<'_> {
        Block::default()
            .title(format!(" {title} "))
            .title_style(Style::default().fg(ORANGE).add_modifier(Modifier::BOLD))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(SURFACE))
            .style(Style::default().bg(BG))
    }

    fn field_line(&self, label: &str, f: Focus, secret: bool, value: &str) -> Line<'_> {
        let focused = self.focus == Some(f);
        let shown = if secret {
            "*".repeat(value.len())
        } else {
            value.to_string()
        };
        let cursor = if focused { "▌" } else { "" };
        Line::from(vec![
            Span::styled(
                format!("  {label}: "),
                Style::default().fg(if focused { ORANGE } else { DIM }),
            ),
            Span::styled(format!("{shown}{cursor}"), Style::default().fg(TEXT)),
        ])
    }

    // -- unlock ----------------------------------------------------------
    fn draw_logo(&self, f: &mut Frame, area: Rect) {
        // Exact encode size: v8's fixed-size Image does not react to area
        // resizes, and a bigger box produced a second ghost copy on Ghostty.
        let la = Rect::new(
            area.x,
            area.y,
            area.width.min(LOGO_W),
            area.height.min(LOGO_H),
        );
        match &self.logo {
            // kitty / sixel / iterm2 / halfblocks, picked at startup
            Some(proto) => {
                f.render_widget(RatImage::new(proto), la);
            }
            None => {
                let lines: Vec<Line> = ASCII_LOGO
                    .iter()
                    .map(|l| Line::styled(format!("  {l}"), Style::default().fg(ORANGE)))
                    .collect();
                f.render_widget(Paragraph::new(lines), la);
            }
        }
    }

    fn draw_unlock(&self, f: &mut Frame, area: Rect) {
        // Build the form first so the panel can size to its content: the
        // restore form adds two fields and pasted seed words wrap across
        // several rows — a fixed-height panel clipped them.
        let panel_w = 80.min(area.width);
        let inner_w = panel_w.saturating_sub(2);
        let with_logo = inner_w >= 62;
        let form_w = if with_logo { inner_w - 26 } else { inner_w };

        let mut lines = vec![
            Line::styled(
                "  xmrtui — monero wallet",
                Style::default().fg(ORANGE).add_modifier(Modifier::BOLD),
            ),
            Line::raw(""),
            Line::from(vec![
                Span::styled("  mode: ", Style::default().fg(DIM)),
                Span::styled(
                    self.unlock_mode.label(),
                    Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
                ),
                Span::styled("   (/create /restore /open)", Style::default().fg(DIM)),
            ]),
            Line::raw(""),
            self.field_line("wallet name", Focus::UName, false, &self.u_name),
            self.field_line("password", Focus::UPassword, true, &self.u_password),
        ];
        if self.unlock_mode == UnlockMode::Restore {
            // Live word count: catches truncated pastes before unlock.
            let n = self.u_seed.split_whitespace().count();
            let label = if n > 0 {
                format!("seed (25 words) — {n}/25")
            } else {
                "seed (25 words)".to_string()
            };
            lines.push(self.field_line(&label, Focus::USeed, false, &self.u_seed));
            lines.push(self.field_line(
                "restore height (0=full)",
                Focus::UHeight,
                false,
                &self.u_height,
            ));
        }
        lines.push(self.field_line("daemon url", Focus::UDaemon, false, &self.u_daemon));
        let names: Vec<&str> = crate::nodes::for_network_idx(self.network_idx)
            .iter()
            .take(5)
            .map(|r| r.label)
            .collect();
        lines.push(Line::styled(
            format!("  nodes: {} … (full list in /node)", names.join(" · ")),
            Style::default().fg(DIM),
        ));
        lines.push(Line::from(vec![
            Span::styled("  network: ", Style::default().fg(DIM)),
            Span::styled(self.network_name(), Style::default().fg(TEXT)),
            Span::styled("   (/network stagenet)", Style::default().fg(DIM)),
        ]));
        lines.push(Line::raw(""));
        if !self.unlock_msg.is_empty() {
            lines.push(Line::styled(
                format!("  {}", self.unlock_msg),
                Style::default().fg(RED),
            ));
        }
        // No field focused → keystrokes go to the `/` prompt. Say so,
        // otherwise the form looks broken (typing does nothing visible).
        if self.focus.is_none() {
            lines.push(Line::styled(
                "  [tab] edit fields · type / for commands",
                Style::default().fg(DIM),
            ));
        }
        // Daemon status lives here too: /connect works wallet-free,
        // so "connected, tip N" must be visible before unlock.
        lines.push(self.toast_line());

        let rows = visual_rows(&lines, form_w.max(1) as usize) as u16;
        let panel_h = rows.saturating_add(2).max(14).min(area.height.max(3));
        let outer = centered(area, panel_w, panel_h);
        f.render_widget(self.panel("Unlock"), outer);
        let inner = self.panel("Unlock").inner(outer);
        // Logo left, form right. Narrow terminals get form only.
        let form_area = if with_logo {
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Length(26), Constraint::Min(0)])
                .split(inner);
            self.draw_logo(f, cols[0]);
            cols[1]
        } else {
            inner
        };
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), form_area);
    }

    // -- seed backup -------------------------------------------------------
    fn draw_backup(&self, f: &mut Frame, area: Rect) {
        let words = self.pending_backup.as_deref().unwrap_or("");
        let mut lines = vec![
            Line::styled(
                "  BACK UP THESE 25 WORDS — shown once, never again",
                Style::default().fg(RED).add_modifier(Modifier::BOLD),
            ),
            Line::raw(""),
        ];
        let ws: Vec<&str> = words.split_whitespace().collect();
        for (row, chunk) in ws.chunks(5).enumerate() {
            let mut spans = vec![Span::raw("  ")];
            for (i, w) in chunk.iter().enumerate() {
                spans.push(Span::styled(
                    format!("{:02} ", row * 5 + i + 1),
                    Style::default().fg(DIM),
                ));
                spans.push(Span::styled(format!("{w:<12}"), Style::default().fg(TEXT)));
            }
            lines.push(Line::from(spans));
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "  [enter] i wrote them down (wallet file is encrypted, but paper wins)",
            Style::default().fg(DIM),
        ));
        let inner = centered(area, 76, 14);
        f.render_widget(
            Paragraph::new(lines).block(self.panel("Seed backup")),
            inner,
        );
    }

    // -- main ---------------------------------------------------------------
    fn draw_header(&self, f: &mut Frame, area: Rect) {
        let v = &self.view;
        let ratio = if v.tip > 0 {
            (v.scanned.min(v.tip) as f64) / (v.tip.max(1) as f64)
        } else {
            0.0
        };
        let synced = v.tip > 0 && v.scanned >= v.tip;
        let dot = if self.daemon.url.is_empty() {
            "○"
        } else if synced {
            "●"
        } else {
            "◌"
        };
        let dot_color = if synced { GREEN } else { ORANGE };
        let left = format!(
            "  {} XMR  ·  {} unlocked",
            format_xmr_short(v.balance),
            format_xmr_short(v.unlocked)
        );
        let right = format!(
            "{} {} {}",
            self.network_name(),
            dot,
            if synced { "synced" } else { "syncing" }
        );
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Length(1),
                Constraint::Min(0),
            ])
            .split(area);
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Length(1)])
            .split(chunks[0]);
        // Right-align the status instead of padding by byte length: · and
        // the sync dots are multibyte, so byte counts drift the column
        // math. Both halves render on the same row — a Paragraph only
        // paints its own glyphs, so the overlay is safe.
        f.render_widget(
            Paragraph::new(Line::styled(
                left,
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            )),
            rows[0],
        );
        f.render_widget(
            Paragraph::new(Line::styled(right, Style::default().fg(dot_color)))
                .alignment(Alignment::Right),
            rows[0],
        );
        f.render_widget(
            Paragraph::new(Line::styled(
                format!("  {} @ {}", self.daemon.url, v.tip),
                Style::default().fg(DIM),
            )),
            rows[1],
        );
        f.render_widget(
            Gauge::default()
                .ratio(ratio.min(1.0))
                .gauge_style(Style::default().fg(ORANGE).bg(SURFACE))
                .label(format!("{}/{}", v.scanned, v.tip)),
            chunks[1],
        );
    }

    fn draw_history(&self, f: &mut Frame, area: Rect) {
        let items: Vec<ListItem> = self
            .view
            .history
            .iter()
            .rev()
            .map(|h| {
                let color = if h.kind == '+' { GREEN } else { RED };
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!(" {} ", h.kind),
                        Style::default().fg(color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format_xmr_short(h.amount), Style::default().fg(TEXT)),
                    Span::styled(
                        format!(
                            "  {}  @{}  {}",
                            h.label,
                            h.height,
                            &h.tx_hash[..16.min(h.tx_hash.len())]
                        ),
                        Style::default().fg(DIM),
                    ),
                ]))
            })
            .collect();
        f.render_widget(
            List::new(items).block(
                Block::default()
                    .title(" Activity ")
                    .title_style(Style::default().fg(DIM))
                    .borders(Borders::TOP)
                    .border_style(Style::default().fg(SURFACE)),
            ),
            area,
        );
    }

    fn draw_menu(&self, f: &mut Frame, area: Rect) {
        let items: Vec<ListItem> = self
            .menu_matches()
            .into_iter()
            .take(MENU_MAX)
            .enumerate()
            .map(|(i, m)| {
                let style = if i == self.menu_sel.min(MENU_MAX - 1) {
                    Style::default()
                        .fg(BG)
                        .bg(ORANGE)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(TEXT)
                };
                ListItem::new(Line::from(vec![
                    Span::styled(format!("  /{:<9}", m.name), style),
                    Span::styled(format!(" {}", m.desc), Style::default().fg(DIM)),
                ]))
            })
            .collect();
        f.render_widget(List::new(items), area);
    }

    fn draw_prompt(&self, f: &mut Frame, area: Rect) {
        if self.overlay.is_some() {
            f.render_widget(
                Paragraph::new(Line::styled(
                    "  [tab] field · [enter] ✓ · [esc] close",
                    Style::default().fg(DIM),
                )),
                area,
            );
            return;
        }
        if self.prompt.is_empty() {
            f.render_widget(
                Paragraph::new(Line::styled(
                    "  type / for commands",
                    Style::default().fg(DIM),
                )),
                area,
            );
        } else {
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(format!("  {}", self.prompt), Style::default().fg(TEXT)),
                    Span::styled("▌", Style::default().fg(ORANGE)),
                ])),
                area,
            );
        }
    }

    // -- overlays -------------------------------------------------------------
    fn draw_overlay(&self, f: &mut Frame, area: Rect, o: Overlay) {
        match o {
            Overlay::Send => self.draw_send_overlay(f, area),
            Overlay::Receive => self.draw_receive_overlay(f, area),
            Overlay::Swap => self.draw_swap_overlay(f, area),
            Overlay::Node => self.draw_node_overlay(f, area),
        }
    }

    fn draw_send_overlay(&self, f: &mut Frame, area: Rect) {
        let inner = centered(area, 76, 16);
        let mut lines = vec![
            Line::styled(
                format!("  unlocked {} XMR", format_xmr_short(self.view.unlocked)),
                Style::default().fg(GREEN),
            ),
            Line::raw(""),
            self.field_line("to address", Focus::SAddr, false, &self.s_addr),
            self.field_line("amount XMR", Focus::SAmount, false, &self.s_amount),
            Line::raw(""),
        ];
        if let Some(c) = &self.send_confirm {
            lines.push(Line::styled(
                "  review — [enter] broadcast",
                Style::default().fg(ORANGE).add_modifier(Modifier::BOLD),
            ));
            lines.push(Line::styled(
                format!("  to: {}", c.dest),
                Style::default().fg(TEXT),
            ));
            lines.push(Line::styled(
                format!("  amount: {} XMR", format_xmr_short(c.amount)),
                Style::default().fg(TEXT),
            ));
            lines.push(Line::styled(
                format!(
                    "  inputs: {} ({} XMR) → change+fee back: {} XMR",
                    c.n_inputs,
                    format_xmr_short(c.inputs_sum),
                    format_xmr_short(c.inputs_sum.saturating_sub(c.amount)),
                ),
                Style::default().fg(DIM),
            ));
        }
        if !self.send_msg.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                format!("  {}", self.send_msg),
                Style::default().fg(ORANGE),
            ));
        }
        f.render_widget(Paragraph::new(lines).block(self.panel("Send")), inner);
    }

    fn draw_receive_overlay(&self, f: &mut Frame, area: Rect) {
        let addr = &self.view.address;
        let inner = centered(area, 76, 30);
        let mut lines = vec![
            Line::styled("  main address:", Style::default().fg(DIM)),
            Line::styled(format!("  {addr}"), Style::default().fg(TEXT)),
            Line::raw(""),
        ];
        if !addr.is_empty() {
            if let Ok(code) = qrcode::QrCode::new(addr.as_bytes()) {
                let qr = code
                    .render::<qrcode::render::unicode::Dense1x2>()
                    .dark_color(qrcode::render::unicode::Dense1x2::Dark)
                    .light_color(qrcode::render::unicode::Dense1x2::Light)
                    .build();
                for l in qr.lines().take(20) {
                    lines.push(Line::styled(format!("  {l}"), Style::default().fg(TEXT)));
                }
            }
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "  [enter] copy address",
            Style::default().fg(DIM),
        ));
        f.render_widget(Paragraph::new(lines).block(self.panel("Receive")), inner);
    }

    fn draw_swap_overlay(&self, f: &mut Frame, area: Rect) {
        let s = &self.swap;
        let inner = centered(area, 78, 30);
        let mut lines = vec![
            self.field_line("from", Focus::SwFrom, false, &s.from),
            self.field_line("to", Focus::SwTo, false, &s.to),
            self.field_line("amount from", Focus::SwAmount, false, &s.amount),
            self.field_line(
                "payout address (empty = this wallet)",
                Focus::SwPayout,
                false,
                &s.payout_addr,
            ),
            Line::raw(""),
        ];
        if let Some(r) = &s.rate {
            lines.push(Line::styled(
                format!(
                    "  best: {} {} → {} {} via {}",
                    r.amount_from, s.from, r.amount_to, s.to, r.provider
                ),
                Style::default().fg(GREEN).add_modifier(Modifier::BOLD),
            ));
            for (i, q) in r.quotes.iter().take(6).enumerate() {
                let sel = if i == self.quote_sel { "►" } else { " " };
                lines.push(Line::styled(
                    format!("  {sel} {} → {}  kyc:{}", q.provider, q.amount_to, q.kyc),
                    Style::default().fg(if i == self.quote_sel { ORANGE } else { TEXT }),
                ));
            }
            lines.push(Line::raw(""));
        }
        if let Some(t) = &s.trade {
            lines.push(Line::styled(
                format!("  trade {} [{}]", t.trade_id, t.status.label()),
                Style::default().fg(ORANGE).add_modifier(Modifier::BOLD),
            ));
            lines.push(Line::styled(
                format!("  send exactly {} {} to:", t.amount_from, t.ticker_from),
                Style::default().fg(TEXT),
            ));
            lines.push(Line::styled(
                format!("  {}", t.deposit_addr),
                Style::default().fg(TEXT),
            ));
            if !t.deposit_memo.is_empty() {
                lines.push(Line::styled(
                    format!("  memo: {}", t.deposit_memo),
                    Style::default().fg(TEXT),
                ));
            }
            if t.ticker_from == "xmr" {
                lines.push(Line::styled(
                    "  xmr deposit auto-filled — /send to review + broadcast",
                    Style::default().fg(DIM),
                ));
            }
        }
        if !s.message.is_empty() {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                format!("  {}", s.message),
                Style::default().fg(ORANGE),
            ));
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            format!("  {FEE_NOTE}"),
            Style::default().fg(DIM),
        ));
        f.render_widget(Paragraph::new(lines).block(self.panel("Swap")), inner);
    }

    fn draw_node_overlay(&self, f: &mut Frame, area: Rect) {
        let d = &self.daemon;
        let remotes = crate::nodes::for_network_idx(self.network_idx);
        let sel = self.node_sel.min(remotes.len().saturating_sub(1));
        let mut lines = vec![
            Line::from(vec![
                Span::styled("  mode: ", Style::default().fg(DIM)),
                Span::styled(d.mode_label(), Style::default().fg(TEXT)),
                Span::styled(
                    format!(
                        "   height {}  scanned {}  {}",
                        d.height,
                        d.scanned,
                        if d.synced { "synced" } else { "syncing" }
                    ),
                    Style::default().fg(DIM),
                ),
            ]),
            Line::styled(
                "  remote nodes see your IP + scan pattern — run your own when you can",
                Style::default().fg(DIM),
            ),
            Line::raw(""),
        ];
        for (i, r) in remotes.iter().enumerate() {
            let connected = !d.url.is_empty() && d.url == r.url();
            let (mark, style) = if connected {
                ("●", Style::default().fg(GREEN).add_modifier(Modifier::BOLD))
            } else if i == sel {
                (
                    "►",
                    Style::default().fg(ORANGE).add_modifier(Modifier::BOLD),
                )
            } else {
                (" ", Style::default().fg(TEXT))
            };
            lines.push(Line::from(vec![
                Span::styled(format!("  {mark} "), style),
                Span::styled(format!("{:<14}", r.label), style),
                Span::styled(r.host, Style::default().fg(DIM)),
            ]));
        }
        lines.push(Line::raw(""));
        lines.push(self.field_line("custom host[:port]", Focus::NodeUrl, false, &self.node_url));
        lines.push(Line::styled(
            "  [enter] connect highlighted (or custom)  [↑↓] pick",
            Style::default().fg(DIM),
        ));
        #[cfg(feature = "local-node")]
        lines.push(Line::styled(
            "  or /node local — embedded cuprate (~200GB mainnet, stagenet first)",
            Style::default().fg(DIM),
        ));
        #[cfg(not(feature = "local-node"))]
        lines.push(Line::styled(
            "  embedded node needs `--features local-node` (AGPL) build",
            Style::default().fg(DIM),
        ));
        let inner = centered(area, 78, 24);
        f.render_widget(Paragraph::new(lines).block(self.panel("Node")), inner);
    }
}

fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    Rect::new(x, y, w.min(area.width), h.min(area.height))
}

/// Estimated wrapped row count so panels can size to their content.
/// Word wrap can add a row per long line; the -2 slack overestimates
/// slightly rather than clipping the last field.
fn visual_rows(lines: &[Line<'_>], width: usize) -> usize {
    let w = width.saturating_sub(2).max(1);
    lines
        .iter()
        .map(|l| {
            let n: usize = l.spans.iter().map(|s| s.content.chars().count()).sum();
            n.div_ceil(w).max(1)
        })
        .sum()
}
