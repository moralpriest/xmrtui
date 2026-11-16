//! Design tokens.
//!
//! The rules the whole UI leans on:
//!   * accent orange means *interactive* — focus, selection, keys, the
//!     active pane title. Nothing else, so it stays meaningful.
//!   * green means money in / ok. Red means *error only*, so an outgoing
//!     payment never looks like a failure.
//!   * every surface is a rounded card on a near-black desk; the card
//!     border is structure, not decoration.
//!   * one glyph vocabulary, one gutter, one label column.

use ratatui::style::{Color, Modifier, Style};

pub const ACCENT: Color = Color::Rgb(0xFF, 0x7A, 0x18);
/// Soft end of the balance gradient. One step, not a theme: the hero
/// number is the only thing that gets it.
pub const ACCENT_SOFT: Color = Color::Rgb(0xFF, 0xD6, 0xA3);
pub const BG: Color = Color::Rgb(0x10, 0x11, 0x15);
/// Panel fill: one step above the desk, so cards read as raised.
pub const CARD: Color = Color::Rgb(0x18, 0x1A, 0x20);
pub const SURFACE: Color = Color::Rgb(0x23, 0x26, 0x2E);
pub const BORDER: Color = Color::Rgb(0x30, 0x34, 0x3E);
pub const TEXT: Color = Color::Rgb(0xEC, 0xEA, 0xE6);
pub const MUTED: Color = Color::Rgb(0x8F, 0x95, 0xA3);
pub const OK: Color = Color::Rgb(0x4A, 0xD0, 0x8A);
pub const ERR: Color = Color::Rgb(0xE8, 0x5D, 0x5D);

/// Left gutter for every pane, and the value column inside a form field.
pub const GUTTER: u16 = 2;
pub const LABEL_W: u16 = 13;

/// Glyphs, defined once so the app draws one alphabet.
pub const IN: &str = "▲";
pub const OUT: &str = "▼";
/// Focus bar at the left edge of the focused field.
pub const BAR: &str = "▎";
/// Selected row (table highlight symbol).
pub const SEL: &str = "►";
pub const TICK: &str = "✓";
pub const CROSS: &str = "✗";
pub const HAIRLINE: char = '─';
/// Braille spinner — the 100ms draw loop advances it for free.
pub const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn accent() -> Style {
    Style::default().fg(ACCENT)
}
pub fn accent_bold() -> Style {
    accent().add_modifier(Modifier::BOLD)
}
pub fn accent_soft() -> Style {
    Style::default().fg(ACCENT_SOFT)
}
pub fn text() -> Style {
    Style::default().fg(TEXT)
}
pub fn muted() -> Style {
    Style::default().fg(MUTED)
}
pub fn rule() -> Style {
    Style::default().fg(SURFACE)
}
pub fn ok() -> Style {
    Style::default().fg(OK)
}
pub fn err() -> Style {
    Style::default().fg(ERR)
}
/// Inverted fill: the active tab, the highlighted palette row.
pub fn chip() -> Style {
    Style::default()
        .fg(BG)
        .bg(ACCENT)
        .add_modifier(Modifier::BOLD)
}
/// Bar background for the title and footer rows.
pub fn bar() -> Style {
    Style::default().bg(SURFACE)
}
/// Card outline: every pane is a rounded box on this.
pub fn border() -> Style {
    Style::default().fg(BORDER)
}
/// Card fill, applied to the block so the inside matches the outline.
pub fn card() -> Style {
    Style::default().bg(CARD)
}
/// Focus fill for an editable field.
pub fn field() -> Style {
    Style::default().bg(SURFACE)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Info,
    Ok,
    Err,
}

impl Severity {
    pub fn style(self) -> Style {
        match self {
            Self::Info => muted(),
            Self::Ok => ok(),
            Self::Err => err(),
        }
    }
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Info => "·",
            Self::Ok => TICK,
            Self::Err => CROSS,
        }
    }
}

/// `s` clipped to `w` columns with a trailing ellipsis. Every table cell
/// and long address goes through this so nothing spills into the next
/// column and shreds the alignment.
pub fn clip(s: &str, w: usize) -> String {
    if w == 0 {
        return String::new();
    }
    if s.chars().count() <= w {
        return s.to_string();
    }
    if w == 1 {
        return "…".to_string();
    }
    let keep: String = s.chars().take(w - 1).collect();
    format!("{keep}…")
}

/// Thousands separators: heights and tips are read as columns, so the
/// grouping has to line up.
pub fn num(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Greedy word wrap, used for values that span rows (a pasted 25-word
/// seed). The cursor is placed by row index, so the wrap has to be
/// computed here rather than left to `Paragraph::wrap`.
pub fn wrap_words(s: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![s.to_string()];
    }
    let mut rows: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let extra = word.chars().count() + usize::from(!cur.is_empty());
        if !cur.is_empty() && cur.chars().count() + extra > width {
            rows.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() || rows.is_empty() {
        rows.push(cur);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_keeps_width() {
        assert_eq!(clip("abc", 5), "abc");
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(clip("abc", 1), "…");
        assert_eq!(clip("abc", 0), "");
    }

    #[test]
    fn num_groups_by_three() {
        assert_eq!(num(0), "0");
        assert_eq!(num(999), "999");
        assert_eq!(num(1_000), "1,000");
        assert_eq!(num(2_845_102), "2,845,102");
    }

    #[test]
    fn wrap_respects_width() {
        // "a bb" is 4 columns, so a width-3 wrap has to break after "a".
        assert_eq!(wrap_words("a bb ccc", 3), vec!["a", "bb", "ccc"]);
        assert_eq!(wrap_words("aaa bb cc", 4), vec!["aaa", "bb", "cc"]);
        assert_eq!(wrap_words("", 4), vec![""]);
    }
}
