//! Design tokens.
//!
//! The rules the whole UI leans on:
//!   * accent means *interactive* — focus, selection, keys, the active
//!     pane title. Nothing else, so it stays meaningful. The hue is the
//!     one thing a theme is allowed to change about it.
//!   * green means money in / ok. Red means *error only*, so an outgoing
//!     payment never looks like a failure. Both keep their meaning in
//!     every palette.
//!   * every surface is a rounded card one step above the desk; the card
//!     border is structure, not decoration.
//!   * one glyph vocabulary, one gutter, one label column.
//!
//! The palette is read through [`palette`] on every draw, so `/theme`
//! recolours a running app — the tokens are data, not constants, for
//! exactly that reason.

use ratatui::style::{Color, Modifier, Style};
use std::sync::atomic::{AtomicUsize, Ordering};

/// One colour scheme. `rule` is separate from `surface` because a
/// hairline needs to stay visible on both a dark desk and a light page,
/// where the same fill would be a thick line or no line at all.
#[derive(Clone, Copy)]
pub struct Palette {
    pub name: &'static str,
    /// Interactive: focus, selection, keys, the active pane title.
    pub accent: Color,
    /// Soft end of the balance gradient — the hero number is the only
    /// thing that gets it.
    pub accent_soft: Color,
    /// The desk behind the cards.
    pub bg: Color,
    /// Panel fill: one step above the desk, so cards read as raised.
    pub card: Color,
    /// Field fill and the title/footer bars.
    pub surface: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub ok: Color,
    pub err: Color,
    pub rule: Color,
}

pub static PALETTES: &[Palette] = &[
    Palette {
        name: "ember",
        accent: Color::Rgb(0xFF, 0x7A, 0x18),
        accent_soft: Color::Rgb(0xFF, 0xD6, 0xA3),
        bg: Color::Rgb(0x10, 0x11, 0x15),
        card: Color::Rgb(0x18, 0x1A, 0x20),
        surface: Color::Rgb(0x23, 0x26, 0x2E),
        border: Color::Rgb(0x30, 0x34, 0x3E),
        text: Color::Rgb(0xEC, 0xEA, 0xE6),
        muted: Color::Rgb(0x8F, 0x95, 0xA3),
        ok: Color::Rgb(0x4A, 0xD0, 0x8A),
        err: Color::Rgb(0xE8, 0x5D, 0x5D),
        rule: Color::Rgb(0x23, 0x26, 0x2E),
    },
    Palette {
        name: "mint",
        accent: Color::Rgb(0x3F, 0xD0, 0x8A),
        accent_soft: Color::Rgb(0xA7, 0xF3, 0xD0),
        bg: Color::Rgb(0x0C, 0x13, 0x10),
        card: Color::Rgb(0x13, 0x1C, 0x17),
        surface: Color::Rgb(0x1B, 0x27, 0x21),
        border: Color::Rgb(0x27, 0x36, 0x2D),
        text: Color::Rgb(0xE8, 0xF1, 0xEA),
        muted: Color::Rgb(0x86, 0xA0, 0x92),
        ok: Color::Rgb(0x5B, 0xE4, 0x9B),
        err: Color::Rgb(0xEF, 0x6A, 0x6A),
        rule: Color::Rgb(0x1B, 0x27, 0x21),
    },
    Palette {
        name: "ice",
        accent: Color::Rgb(0x4C, 0x9A, 0xFF),
        accent_soft: Color::Rgb(0xBB, 0xD6, 0xFF),
        bg: Color::Rgb(0x0B, 0x10, 0x17),
        card: Color::Rgb(0x12, 0x19, 0x23),
        surface: Color::Rgb(0x1A, 0x24, 0x31),
        border: Color::Rgb(0x25, 0x32, 0x44),
        text: Color::Rgb(0xE6, 0xED, 0xF6),
        muted: Color::Rgb(0x85, 0x95, 0xAB),
        ok: Color::Rgb(0x45, 0xD6, 0xA5),
        err: Color::Rgb(0xF0, 0x6A, 0x72),
        rule: Color::Rgb(0x1A, 0x24, 0x31),
    },
    Palette {
        name: "plum",
        accent: Color::Rgb(0xB9, 0x8C, 0xFF),
        accent_soft: Color::Rgb(0xE7, 0xD4, 0xFF),
        bg: Color::Rgb(0x12, 0x0F, 0x17),
        card: Color::Rgb(0x1A, 0x16, 0x22),
        surface: Color::Rgb(0x24, 0x1E, 0x2E),
        border: Color::Rgb(0x32, 0x2A, 0x3F),
        text: Color::Rgb(0xED, 0xE8, 0xF4),
        muted: Color::Rgb(0x9A, 0x90, 0xAB),
        ok: Color::Rgb(0x5B, 0xE0, 0xA6),
        err: Color::Rgb(0xF0, 0x73, 0x7D),
        rule: Color::Rgb(0x24, 0x1E, 0x2E),
    },
    Palette {
        name: "paper",
        accent: Color::Rgb(0xC2, 0x41, 0x0C),
        accent_soft: Color::Rgb(0xEA, 0x58, 0x0C),
        bg: Color::Rgb(0xF4, 0xF1, 0xEC),
        card: Color::Rgb(0xFB, 0xF9, 0xF6),
        surface: Color::Rgb(0xEA, 0xE5, 0xDC),
        border: Color::Rgb(0xD6, 0xD0, 0xC4),
        text: Color::Rgb(0x1C, 0x1B, 0x19),
        muted: Color::Rgb(0x6E, 0x6A, 0x62),
        ok: Color::Rgb(0x14, 0x7D, 0x4F),
        err: Color::Rgb(0xB4, 0x23, 0x18),
        rule: Color::Rgb(0xDD, 0xD7, 0xCB),
    },
];

/// Index into [`PALETTES`], the only mutable piece of the theme. Relaxed
/// is enough: a draw reads it once and a frame may lag a switch by a
/// few milliseconds without anybody noticing.
static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// The palette every style below is built from.
pub fn palette() -> &'static Palette {
    &PALETTES[CURRENT.load(Ordering::Relaxed)]
}

/// Switch to the named palette, case-insensitively. Returns the canonical
/// name, or `None` if there is no such theme — an unknown name leaves the
/// current one alone rather than picking a fallback.
pub fn set(name: &str) -> Option<&'static str> {
    let want = name.trim().to_lowercase();
    let (i, p) = PALETTES.iter().enumerate().find(|(_, p)| p.name == want)?;
    CURRENT.store(i, Ordering::Relaxed);
    Some(p.name)
}

/// Theme names in menu order, default first.
pub fn names() -> impl Iterator<Item = &'static str> {
    PALETTES.iter().map(|p| p.name)
}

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
    Style::default().fg(palette().accent)
}
pub fn accent_bold() -> Style {
    accent().add_modifier(Modifier::BOLD)
}
pub fn accent_soft() -> Style {
    Style::default().fg(palette().accent_soft)
}
pub fn text() -> Style {
    Style::default().fg(palette().text)
}
pub fn muted() -> Style {
    Style::default().fg(palette().muted)
}
pub fn rule() -> Style {
    Style::default().fg(palette().rule)
}
pub fn ok() -> Style {
    Style::default().fg(palette().ok)
}
pub fn err() -> Style {
    Style::default().fg(palette().err)
}
/// Inverted fill: the active tab, the highlighted palette row.
pub fn chip() -> Style {
    let p = palette();
    Style::default()
        .fg(p.bg)
        .bg(p.accent)
        .add_modifier(Modifier::BOLD)
}
/// Bar background for the title and footer rows.
pub fn bar() -> Style {
    Style::default().bg(palette().surface)
}
/// Card outline: every pane is a rounded box on this.
pub fn border() -> Style {
    Style::default().fg(palette().border)
}
/// Card fill, applied to the block so the inside matches the outline.
pub fn card() -> Style {
    Style::default().bg(palette().card)
}
/// Focus fill for an editable field.
pub fn field() -> Style {
    Style::default().bg(palette().surface)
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
    fn every_style_reads_the_current_palette() {
        let was = palette().name;
        assert_eq!(set("PAPER"), Some("paper"));
        let p = palette();
        assert_eq!(chip().fg, Some(p.bg));
        assert_eq!(chip().bg, Some(p.accent));
        assert_eq!(bar().bg, Some(p.surface));
        assert_eq!(card().bg, Some(p.card));
        assert_eq!(accent().fg, Some(p.accent));
        assert_eq!(text().fg, Some(p.text));
        // An unknown name changes nothing, rather than falling back to
        // the first palette under the user.
        assert_eq!(set("chartreuse"), None);
        assert_eq!(palette().name, "paper");
        assert_eq!(set(was), Some(was));
    }

    /// WCAG relative luminance, so a palette cannot ship unreadable text.
    fn contrast(a: Color, b: Color) -> f32 {
        let lum = |c: Color| {
            let Color::Rgb(r, g, b) = c else {
                panic!("palette colours are RGB")
            };
            let ch = |v: u8| {
                let v = v as f32 / 255.0;
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b)
        };
        let (la, lb) = (lum(a), lum(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn palettes_stay_readable() {
        for p in PALETTES {
            // Body text on a card and on the desk it sits on.
            for bg in [p.card, p.bg, p.surface] {
                assert!(
                    contrast(p.text, bg) >= 7.0,
                    "{}: text on surface is {:.1}:1",
                    p.name,
                    contrast(p.text, bg)
                );
            }
            // Secondary text only has to clear the AA threshold.
            assert!(
                contrast(p.muted, p.card) >= 4.5,
                "{}: muted is {:.1}:1",
                p.name,
                contrast(p.muted, p.card)
            );
            // Accent, ok and err are read as words, not as decoration.
            for (what, c) in [("accent", p.accent), ("ok", p.ok), ("err", p.err)] {
                assert!(
                    contrast(c, p.card) >= 4.5,
                    "{}: {what} is {:.1}:1",
                    p.name,
                    contrast(c, p.card)
                );
            }
            // The chip is inverted text, so its own pair matters.
            assert!(
                contrast(p.bg, p.accent) >= 4.5,
                "{}: chip text is {:.1}:1",
                p.name,
                contrast(p.bg, p.accent)
            );
            // Hairlines and card outlines only have to be visible.
            assert!(
                contrast(p.rule, p.card) >= 1.1,
                "{}: rule is invisible",
                p.name
            );
            assert!(
                contrast(p.border, p.card) >= 1.15,
                "{}: border is invisible",
                p.name
            );
        }
    }

    #[test]
    fn names_are_unique_and_start_with_the_default() {
        let names: Vec<&str> = names().collect();
        assert_eq!(names[0], "ember");
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len());
    }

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
