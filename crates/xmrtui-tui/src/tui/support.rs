use super::*;

pub(super) fn clock() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (_, _, _, hour, minute) = local_parts(secs);
    format!("{hour:02}:{minute:02}:{:02}", secs % 60)
}

pub(super) fn clamp(v: i32, n: usize) -> usize {
    if n == 0 {
        0
    } else {
        (v.max(0) as usize).min(n - 1)
    }
}

/// A display QR: low error correction, because the address is printed
/// next to it in full and scanners only have to read it once. It buys the
/// rows and columns a 24-row terminal doesn't have. The quiet zone the
/// renderer adds is kept whenever the window can afford it: it is what a
/// The mark and colour for a trade's state. A live trade is the thing to
/// act on, a closed one says how it ended, and the middle steps spin on
/// the draw loop's own clock (the same one the sync line uses).
pub(super) fn status_face(status: &swap::TradeStatus, born: Instant) -> (String, Style) {
    use swap::TradeStatus::*;
    match status {
        New | Waiting => ("●".to_string(), theme::accent_bold()),
        // `hold` is a review, not an ending: it spins like the other
        // live states, and its label sends the reader to support.
        Confirming | Sending | Held => {
            let i = (born.elapsed().as_millis() / SPIN_MS) as usize % theme::SPIN.len();
            (theme::SPIN[i].to_string(), theme::accent())
        }
        Finished => (theme::TICK.to_string(), theme::ok()),
        Failed | Halted | Expired | Overdue => (theme::CROSS.to_string(), theme::err()),
        Refunded | Unknown => ("●".to_string(), theme::muted()),
    }
}

/// camera uses to find the code. `qr_rows_fitted` is what trims it on a
/// short window rather than showing nothing.
pub(super) fn qr_rows(payload: &str) -> Option<Vec<String>> {
    qr_rows_quiet(payload, true)
}

/// The same code without its quiet zone. A 25-row window has 21 rows
/// inside the card: the four-module margin costs two of them, and four
/// rows of margin is a luxury next to showing no code at all. The card's
/// light fill around the code is the quiet zone in that case.
pub(super) fn qr_rows_quiet(payload: &str, quiet: bool) -> Option<Vec<String>> {
    if payload.is_empty() {
        return None;
    }
    let code =
        qrcode::QrCode::with_error_correction_level(payload.as_bytes(), qrcode::EcLevel::L).ok()?;
    let qr = code
        .render::<qrcode::render::unicode::Dense1x2>()
        .quiet_zone(quiet)
        .dark_color(qrcode::render::unicode::Dense1x2::Dark)
        .light_color(qrcode::render::unicode::Dense1x2::Light)
        .build();
    Some(qr.lines().map(str::to_string).collect())
}

/// The code sized for `height` rows: the full one when it fits, else the
/// one without the quiet zone. It returns the trimmed code even when that
/// is still too tall, so the caller can say how many rows are missing.
pub(super) fn qr_rows_fitted(payload: &str, height: u16) -> Option<Vec<String>> {
    let full = qr_rows(payload)?;
    if full.len() <= height as usize {
        return Some(full);
    }
    qr_rows_quiet(payload, false)
}

/// The columns those rows need, quiet zone included.
pub(super) fn qr_width(rows: &[String]) -> u16 {
    rows.iter().map(|l| l.chars().count()).max().unwrap_or(0) as u16
}

/// Every pane is one rounded card: outline, title in the top border, and
/// the card fill painted underneath the content. Returns the inner rect.
pub(super) fn card(f: &mut Frame, area: Rect, title: &str) -> Rect {
    card_pad(f, area, title, 2)
}

/// The same card with the version tucked into the top-right corner of the
/// border, opposite the title on the launch screen.
pub(super) fn card_with_version(f: &mut Frame, area: Rect, title: &str, version: &str) -> Rect {
    card_pad_with_right(f, area, title, Some(version), 2, theme::border())
}

/// The same card with a border that is not the resting colour — the hero
/// uses it while a payment is flashing.
pub(super) fn card_border(f: &mut Frame, area: Rect, title: &str, border: Style) -> Rect {
    card_pad_border(f, area, title, 2, border)
}

/// `pad` columns of breathing room on each side. The QR card uses none:
/// one column of padding is enough to push a code out of its own box.
pub(super) fn card_pad(f: &mut Frame, area: Rect, title: &str, pad: u16) -> Rect {
    card_pad_border(f, area, title, pad, theme::border())
}

pub(super) fn card_pad_border(
    f: &mut Frame,
    area: Rect,
    title: &str,
    pad: u16,
    border: Style,
) -> Rect {
    card_pad_with_right(f, area, title, None, pad, border)
}

pub(super) fn card_pad_with_right(
    f: &mut Frame,
    area: Rect,
    title: &str,
    right_title: Option<&str>,
    pad: u16,
    border: Style,
) -> Rect {
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border)
        .style(theme::card())
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(title.to_string(), theme::accent_bold()),
            Span::raw(" "),
        ]))
        .padding(Padding::horizontal(pad));
    if let Some(right) = right_title {
        block = block.title_top(
            Line::from(vec![
                Span::raw(" "),
                Span::styled(right.to_string(), theme::muted()),
                Span::raw(" "),
            ])
            .right_aligned(),
        );
    }
    let inner = block.inner(area);
    f.render_widget(block, area);
    inner
}

pub(super) fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) = (a, b) else {
        return a;
    };
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color::Rgb(f(ar, br), f(ag, bg), f(ab, bb))
}

/// The hero number: orange at the left, warm cream at the right, then the
/// ticker. Spans so the gradient survives line wrapping and centering.
pub(super) fn balance_spans(amount: &str) -> Vec<Span<'static>> {
    let chars: Vec<char> = amount.chars().collect();
    let n = chars.len().max(1) as f32;
    let (from, to) = {
        let p = theme::palette();
        (p.accent, p.accent_soft)
    };
    let mut spans: Vec<Span<'static>> = chars
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let color = lerp_color(from, to, i as f32 / n);
            Span::styled(
                c.to_string(),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            )
        })
        .collect();
    spans.push(Span::styled(
        " XMR",
        Style::default().fg(to).add_modifier(Modifier::BOLD),
    ));
    spans
}

/// Builds a pane's lines while tracking where the focused field is:
/// ratatui can draw a Paragraph but can't report where it put anything,
/// so the cursor position is computed as the rows are laid out.
pub(super) struct Form {
    pub(super) lines: Vec<Line<'static>>,
    pub(super) x: u16,
    pub(super) y: u16,
    pub(super) w: u16,
    pub(super) focus: Option<Focus>,
    pub(super) cursor: Option<Position>,
}

impl Form {
    pub(super) fn new(area: Rect) -> Self {
        Self {
            lines: Vec::new(),
            x: area.x,
            y: area.y,
            w: area.width,
            focus: None,
            cursor: None,
        }
    }

    pub(super) fn set_focus(&mut self, f: Option<Focus>) {
        self.focus = f;
    }

    pub(super) fn rows(&mut self, spans: Vec<Span<'static>>) {
        self.lines.push(Line::from(spans));
        self.y = self.y.saturating_add(1);
    }

    pub(super) fn blank(&mut self) {
        self.rows(vec![]);
    }

    /// Content rows indent past the focus-bar column, so a pane's
    /// headings, key/value rows and fields all share one left edge.
    pub(super) fn lead(&self) -> Vec<Span<'static>> {
        vec![
            Span::raw(" ".repeat(theme::GUTTER as usize)),
            Span::raw("  "),
        ]
    }

    pub(super) fn label(&self, k: &str) -> Span<'static> {
        Span::styled(
            format!("{k:<w$} ", w = theme::LABEL_W as usize),
            theme::muted(),
        )
    }

    pub(super) fn raw(&mut self, text: &str, style: Style) {
        let mut spans = self.lead();
        spans.push(Span::styled(text.to_string(), style));
        self.rows(spans);
    }

    /// A continuation row of a key/value pair, aligned to the value
    /// column so wrapped values read as one field.
    pub(super) fn value(&mut self, text: &str, style: Style) {
        let mut spans = vec![Span::raw(" ".repeat(VALUE_X as usize))];
        spans.push(Span::styled(text.to_string(), style));
        self.rows(spans);
    }

    pub(super) fn dim(&mut self, text: &str) {
        self.raw(text, theme::muted());
    }

    /// A paragraph too long for one row, wrapped on words at the pane's
    /// width. The continuation rows keep the content indent, so a wrapped
    /// note still reads as one block rather than spilling to the border.
    pub(super) fn wrap(&mut self, text: &str, style: Style) {
        let indent = theme::GUTTER as usize + 2;
        let width = (self.w as usize).saturating_sub(indent).max(1);
        let mut line = String::new();
        for word in text.split_whitespace() {
            let fits = line.chars().count() + 1 + word.chars().count() <= width;
            if !line.is_empty() && !fits {
                self.wrapped_row(&line, indent, style);
                line.clear();
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        if !line.is_empty() {
            self.wrapped_row(&line, indent, style);
        }
    }

    pub(super) fn wrapped_row(&mut self, text: &str, indent: usize, style: Style) {
        let mut spans = vec![Span::raw(" ".repeat(indent))];
        spans.push(Span::styled(text.to_string(), style));
        self.rows(spans);
    }

    pub(super) fn heading(&mut self, text: &str) {
        let mut spans = self.lead();
        spans.push(Span::styled(text.to_string(), theme::accent_bold()));
        self.rows(spans);
    }

    pub(super) fn heading_count(&mut self, text: &str, n: usize) {
        let mut spans = self.lead();
        spans.push(Span::styled(text.to_string(), theme::accent_bold()));
        spans.push(Span::styled(format!(" · {n}"), theme::muted()));
        self.rows(spans);
    }

    pub(super) fn hint(&mut self, text: &str) {
        self.raw(text, theme::muted());
    }

    /// A row of key hints: the keys take the accent, what they do stays
    /// muted, so the eye finds the keys without reading the sentence.
    pub(super) fn keys(&mut self, pairs: &[(&str, &str)]) {
        let mut spans = self.lead();
        for (i, (k, d)) in pairs.iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled("  ·  ", theme::rule()));
            }
            spans.push(Span::styled((*k).to_string(), theme::accent_bold()));
            spans.push(Span::raw(" "));
            spans.push(Span::styled((*d).to_string(), theme::muted()));
        }
        self.rows(spans);
    }

    pub(super) fn note(&mut self, sev: Severity, text: &str) {
        let mut spans = self.lead();
        spans.push(Span::styled(sev.glyph().to_string(), sev.style()));
        spans.push(Span::styled(format!(" {text}"), sev.style()));
        self.rows(spans);
    }

    /// Key/value row, optionally with a right-aligned annotation (the
    /// `[c] copy` affordances). Read-only, so an over-long value is
    /// clipped rather than scrolled.
    pub(super) fn kv_end(&mut self, k: &str, v: &str, vstyle: Style, end: Option<(String, Style)>) {
        // 3, not 2: one space of air between the value and the annotation.
        let end_w = end.as_ref().map_or(0, |(t, _)| t.chars().count() + 3);
        let field_w = (self.w as usize)
            .saturating_sub(VALUE_X as usize)
            .saturating_sub(end_w)
            .max(4);
        let mut spans = self.lead();
        spans.push(self.label(k));
        spans.push(Span::styled(theme::clip(v, field_w), vstyle));
        if let Some((txt, st)) = end {
            let pad = (self.w as usize)
                .saturating_sub(VALUE_X as usize + field_w + txt.chars().count() + 1);
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(txt, st));
        }
        self.rows(spans);
    }

    pub(super) fn kv(&mut self, k: &str, v: &str, vstyle: Style) {
        self.kv_end(k, v, vstyle, None);
    }

    pub(super) fn help_row(&mut self, k1: &str, d1: &str, k2: &str, d2: &str) {
        let mut spans = self.lead();
        spans.push(Span::styled(format!("{k1:<10}"), theme::accent_bold()));
        spans.push(Span::styled(format!("{d1:<26}"), theme::text()));
        spans.push(Span::styled(format!("{k2:<10}"), theme::accent_bold()));
        spans.push(Span::styled(d2.to_string(), theme::text()));
        self.rows(spans);
    }

    pub(super) fn hairline(&mut self) {
        let mut spans = self.lead();
        spans.push(Span::styled(
            theme::HAIRLINE
                .to_string()
                .repeat(self.w.saturating_sub(VALUE_X) as usize),
            theme::rule(),
        ));
        self.rows(spans);
    }

    /// The tail of `value` that fits in `field_w` columns, plus how many
    /// characters scrolled off the front. A Monero address is 95
    /// characters, so an editable field has to scroll to keep both the
    /// cursor and the validation annotation on screen.
    pub(super) fn tail(value: &str, field_w: usize) -> (String, usize) {
        let chars: Vec<char> = value.chars().collect();
        if chars.len() <= field_w {
            return (chars.into_iter().collect(), 0);
        }
        let skip = chars.len() - field_w;
        (chars[skip..].iter().collect::<String>(), skip)
    }

    pub(super) fn field_end(
        &mut self,
        label: &str,
        f: Focus,
        value: &str,
        secret: bool,
        end: Option<(String, Style)>,
    ) {
        self.field_end_tint(label, f, value, secret, theme::text(), end);
    }

    /// `field_end`, with the value in a chosen style: an address the app
    /// will use on its own is dim, while one typed here is real input.
    pub(super) fn field_end_tint(
        &mut self,
        label: &str,
        f: Focus,
        value: &str,
        secret: bool,
        vstyle: Style,
        end: Option<(String, Style)>,
    ) {
        let focused = self.focus == Some(f);
        // 3, not 2: one space of air between the value and the annotation.
        let end_w = end.as_ref().map_or(0, |(t, _)| t.chars().count() + 3);
        let field_w = (self.w as usize)
            .saturating_sub(VALUE_X as usize)
            .saturating_sub(end_w)
            .max(4);
        let (raw, _skip) = Self::tail(value, field_w);
        let shown = if secret {
            "*".repeat(raw.chars().count())
        } else {
            raw
        };
        let shown_len = shown.chars().count();
        let mut spans = vec![
            Span::raw(" ".repeat(theme::GUTTER as usize)),
            Span::styled(
                if focused { theme::BAR } else { " " }.to_string(),
                theme::accent(),
            ),
            Span::raw(" "),
        ];
        spans.push(self.label(label));
        spans.push(Span::styled(shown, vstyle));
        if focused {
            let max_x = self.x.saturating_add(self.w.saturating_sub(1));
            let cursor_x = self
                .x
                .saturating_add(VALUE_X)
                .saturating_add(shown_len as u16)
                .min(max_x);
            self.cursor = Some(Position::new(cursor_x, self.y));
        }
        if let Some((txt, st)) = end {
            let pad = (self.w as usize)
                .saturating_sub(VALUE_X as usize + field_w + txt.chars().count() + 1);
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(txt, st));
        }
        // A focused field is a filled input, not just a caret: the whole
        // row gets the surface fill so the eye lands on the editable line.
        if focused {
            for s in &mut spans {
                s.style = s.style.bg(theme::palette().surface);
            }
            let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
            if used < self.w as usize {
                spans.push(Span::styled(
                    " ".repeat(self.w as usize - used),
                    theme::field(),
                ));
            }
        }
        self.rows(spans);
    }

    pub(super) fn field(&mut self, label: &str, f: Focus, value: &str, secret: bool) {
        self.field_end(label, f, value, secret, None);
    }

    /// Two editable fields on one row — `sell BTC → buy XMR` — so a pair
    /// is a single ticket line instead of two stacked ones. Both cells are
    /// short (a ticker), so neither needs the full value column.
    pub(super) fn field_pair(
        &mut self,
        a: (&str, Focus, &str),
        arrow: &str,
        b: (&str, Focus, &str),
    ) {
        let (l1, f1, v1) = a;
        let (l2, f2, v2) = b;
        const CELL: usize = 6;
        let mut spans = vec![
            Span::raw(" ".repeat(theme::GUTTER as usize)),
            Span::styled(
                if self.focus == Some(f1) || self.focus == Some(f2) {
                    theme::BAR
                } else {
                    " "
                }
                .to_string(),
                theme::accent(),
            ),
            Span::raw(" "),
        ];
        let mut used = theme::GUTTER as usize + 2;
        let mut cursor = None;
        for (i, (label, f, v)) in [(l1, f1, v1), (l2, f2, v2)].into_iter().enumerate() {
            if i == 1 {
                spans.push(Span::styled(arrow.to_string(), theme::rule()));
                used += arrow.chars().count();
            }
            let lab = format!("{label:<5} ");
            spans.push(Span::styled(lab.clone(), theme::muted()));
            used += lab.chars().count();
            // A ticker is shown upper case even while it is typed: the
            // field, the chain row and the lists all spell a coin the
            // same way.
            let (shown, skip) = Self::tail(&v.to_uppercase(), CELL);
            let n = shown.chars().count();
            let on = self.focus == Some(f);
            let st = if on {
                theme::text().bg(theme::palette().surface)
            } else {
                theme::text()
            };
            spans.push(Span::styled(shown, st));
            if on {
                let at = (skip + n).min(CELL);
                cursor = Some(Position::new(self.x + (used + at) as u16, self.y));
            }
            used += n;
            if n < CELL {
                let pad = CELL - n;
                spans.push(Span::styled(
                    " ".repeat(pad),
                    if on { theme::field() } else { theme::text() },
                ));
                used += pad;
            }
        }
        if used < self.w as usize {
            spans.push(Span::raw(" ".repeat(self.w as usize - used)));
        }
        self.cursor = self.cursor.or(cursor);
        self.rows(spans);
    }

    /// A value that spills over several rows (a pasted 25-word seed).
    /// Wrapped here rather than by `Paragraph::wrap` so the cursor can
    /// land on the field's *last* row.
    pub(super) fn field_wrapped(&mut self, label: &str, f: Focus, value: &str) {
        let avail = self.w.saturating_sub(VALUE_X).max(8) as usize;
        if value.chars().count() <= avail {
            self.field(label, f, value, false);
            return;
        }
        let chunks = theme::wrap_words(value, avail);
        let focused = self.focus == Some(f);
        let last = chunks.len().saturating_sub(1);
        for (i, chunk) in chunks.iter().enumerate() {
            let mut spans = vec![
                Span::raw(" ".repeat(theme::GUTTER as usize)),
                Span::styled(
                    if focused && i == 0 { theme::BAR } else { " " }.to_string(),
                    theme::accent(),
                ),
                Span::raw(" "),
            ];
            if i == 0 {
                spans.push(self.label(label));
            } else {
                spans.push(Span::raw(" ".repeat(theme::LABEL_W as usize + 1)));
            }
            spans.push(Span::styled(chunk.clone(), theme::text()));
            if focused && i == last {
                self.cursor = Some(Position::new(
                    self.x + VALUE_X + chunk.chars().count() as u16,
                    self.y,
                ));
            }
            self.rows(spans);
        }
    }

    /// Rows filled so far, so a card can be sized to what it holds.
    pub(super) fn height(&self) -> u16 {
        self.lines.len() as u16
    }

    /// Move a form built at a placeholder origin onto the card, taking
    /// the cursor with it.
    pub(super) fn translate(&mut self, x: u16, y: u16) {
        // Where the form started, not where it ended: `rows` walks `y`
        // down as it builds them, so by now `self.y` sits one past the
        // last row. Subtracting that put the caret at the card's top
        // edge — typing a password moved it onto the network line.
        let top = self.y.saturating_sub(self.lines.len() as u16);
        if let Some(c) = self.cursor.as_mut() {
            c.x = c.x.saturating_sub(self.x).saturating_add(x);
            c.y = c.y.saturating_sub(top).saturating_add(y);
        }
        self.x = x;
        self.y = y;
    }

    pub(super) fn finish(self) -> (Vec<Line<'static>>, Option<Position>) {
        (self.lines, self.cursor)
    }
}
