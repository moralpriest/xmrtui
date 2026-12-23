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
//! exactly that reason. `/theme` opens a list you walk with ↑↓ and the
//! whole app behind it changes as you go; Enter keeps the one shown, esc
//! puts back the one that was running.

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
    pub warn: Color,
    pub err: Color,
    pub rule: Color,
}

/// The palettes, default first. Everything after `ember` mirrors a theme
/// Omarchy ships (`theme/<name>/colors.toml` in basecamp/omarchy), so the
/// wallet can match the desktop it runs on: background is the theme's
/// background, text its foreground, accent its accent, ok/err its ANSI
/// green and red. Card, surface and hairline are steps away from the
/// background, since a terminal theme only names the two ends.
///
/// A few of them have no green or red to inherit — Lumon is all blues,
/// Vantablack and White are greyscale. Those get ok/err re-spun at the
/// theme's own weight rather than borrowing a stranger's hue: money in
/// and error out have to stay tellable apart in every palette.
pub static PALETTES: &[Palette] = &[
    Palette {
        name: "ember",
        accent: Color::Rgb(0xFF, 0x66, 0x00),
        accent_soft: Color::Rgb(0xFF, 0xC4, 0x8C),
        bg: Color::Rgb(0x10, 0x11, 0x15),
        card: Color::Rgb(0x18, 0x1A, 0x20),
        surface: Color::Rgb(0x23, 0x26, 0x2E),
        border: Color::Rgb(0x36, 0x3B, 0x47),
        text: Color::Rgb(0xEC, 0xEA, 0xE6),
        muted: Color::Rgb(0x8F, 0x95, 0xA3),
        ok: Color::Rgb(0x4A, 0xD0, 0x8A),
        warn: Color::Rgb(0xE5, 0xC0, 0x7B),
        err: Color::Rgb(0xE8, 0x5D, 0x5D),
        rule: Color::Rgb(0x28, 0x2C, 0x36),
    },
    Palette {
        name: "tokyo-night",
        accent: Color::Rgb(0x7C, 0xA4, 0xF7),
        accent_soft: Color::Rgb(0xB7, 0xCD, 0xFB),
        bg: Color::Rgb(0x1A, 0x1B, 0x26),
        card: Color::Rgb(0x27, 0x28, 0x32),
        surface: Color::Rgb(0x31, 0x32, 0x3C),
        border: Color::Rgb(0x41, 0x42, 0x4B),
        text: Color::Rgb(0xC5, 0xCA, 0xE3),
        muted: Color::Rgb(0x9C, 0xA0, 0xB6),
        ok: Color::Rgb(0x9F, 0xCE, 0x6B),
        warn: Color::Rgb(0xE0, 0xAF, 0x68),
        err: Color::Rgb(0xF7, 0x77, 0x8F),
        rule: Color::Rgb(0x31, 0x32, 0x3C),
    },
    Palette {
        name: "catppuccin",
        accent: Color::Rgb(0x8B, 0xB6, 0xFA),
        accent_soft: Color::Rgb(0xBF, 0xD7, 0xFC),
        bg: Color::Rgb(0x1E, 0x1E, 0x2E),
        card: Color::Rgb(0x2A, 0x2A, 0x39),
        surface: Color::Rgb(0x34, 0x34, 0x43),
        border: Color::Rgb(0x44, 0x44, 0x52),
        text: Color::Rgb(0xCE, 0xD6, 0xF4),
        muted: Color::Rgb(0x9E, 0xA4, 0xBE),
        ok: Color::Rgb(0xA7, 0xE3, 0xA2),
        warn: Color::Rgb(0xF9, 0xE2, 0xAF),
        err: Color::Rgb(0xF3, 0x8C, 0xA9),
        rule: Color::Rgb(0x34, 0x34, 0x43),
    },
    Palette {
        name: "lumon",
        accent: Color::Rgb(0x8D, 0xCB, 0xEB),
        accent_soft: Color::Rgb(0xC0, 0xE2, 0xF4),
        bg: Color::Rgb(0x16, 0x24, 0x2D),
        card: Color::Rgb(0x23, 0x30, 0x39),
        surface: Color::Rgb(0x2D, 0x3A, 0x42),
        border: Color::Rgb(0x3E, 0x49, 0x51),
        text: Color::Rgb(0xD6, 0xE2, 0xEE),
        muted: Color::Rgb(0x9D, 0xAA, 0xB5),
        ok: Color::Rgb(0x54, 0xB8, 0x78),
        warn: Color::Rgb(0xD4, 0xB5, 0x6A),
        err: Color::Rgb(0xCF, 0x8E, 0x90),
        rule: Color::Rgb(0x2D, 0x3A, 0x42),
    },
    Palette {
        name: "ethereal",
        accent: Color::Rgb(0x81, 0x85, 0xDA),
        accent_soft: Color::Rgb(0xBA, 0xBC, 0xEB),
        bg: Color::Rgb(0x06, 0x0B, 0x1E),
        card: Color::Rgb(0x14, 0x18, 0x2A),
        surface: Color::Rgb(0x1F, 0x23, 0x34),
        border: Color::Rgb(0x30, 0x34, 0x44),
        text: Color::Rgb(0xFF, 0xCE, 0xAE),
        muted: Color::Rgb(0xA9, 0x8B, 0x7D),
        ok: Color::Rgb(0x56, 0xB7, 0x79),
        warn: Color::Rgb(0xE6, 0xC3, 0x84),
        err: Color::Rgb(0xED, 0x5D, 0x5C),
        rule: Color::Rgb(0x1F, 0x23, 0x34),
    },
    Palette {
        name: "everforest",
        accent: Color::Rgb(0x8C, 0xC2, 0xBB),
        accent_soft: Color::Rgb(0xC0, 0xDD, 0xDA),
        bg: Color::Rgb(0x2D, 0x35, 0x3B),
        card: Color::Rgb(0x39, 0x40, 0x46),
        surface: Color::Rgb(0x42, 0x49, 0x4F),
        border: Color::Rgb(0x51, 0x57, 0x5C),
        text: Color::Rgb(0xF1, 0xED, 0xE4),
        muted: Color::Rgb(0xBF, 0xBE, 0xB9),
        ok: Color::Rgb(0xA8, 0xC1, 0x81),
        warn: Color::Rgb(0xDB, 0xBC, 0x7F),
        err: Color::Rgb(0xEC, 0xA0, 0xA1),
        rule: Color::Rgb(0x42, 0x49, 0x4F),
    },
    Palette {
        name: "gruvbox",
        accent: Color::Rgb(0x83, 0xB2, 0xA8),
        accent_soft: Color::Rgb(0xBB, 0xD5, 0xCF),
        bg: Color::Rgb(0x28, 0x28, 0x28),
        card: Color::Rgb(0x34, 0x34, 0x34),
        surface: Color::Rgb(0x3E, 0x3E, 0x3E),
        border: Color::Rgb(0x4D, 0x4D, 0x4D),
        text: Color::Rgb(0xE6, 0xDA, 0xC4),
        muted: Color::Rgb(0xB8, 0xAF, 0x9E),
        ok: Color::Rgb(0xAA, 0xB7, 0x67),
        warn: Color::Rgb(0xD7, 0x99, 0x21),
        err: Color::Rgb(0xEE, 0x88, 0x83),
        rule: Color::Rgb(0x3E, 0x3E, 0x3E),
    },
    Palette {
        name: "miasma",
        accent: Color::Rgb(0x9F, 0xA6, 0x7E),
        accent_soft: Color::Rgb(0xCA, 0xCE, 0xB8),
        bg: Color::Rgb(0x22, 0x22, 0x22),
        card: Color::Rgb(0x2E, 0x2E, 0x2E),
        surface: Color::Rgb(0x38, 0x38, 0x38),
        border: Color::Rgb(0x48, 0x48, 0x48),
        text: Color::Rgb(0xD4, 0xD4, 0xC7),
        muted: Color::Rgb(0xA9, 0xA9, 0xA0),
        ok: Color::Rgb(0x87, 0xA5, 0x87),
        warn: Color::Rgb(0xC9, 0xB8, 0x7A),
        err: Color::Rgb(0xCE, 0x8C, 0x8E),
        rule: Color::Rgb(0x38, 0x38, 0x38),
    },
    Palette {
        name: "hackerman",
        accent: Color::Rgb(0x84, 0xFB, 0x9E),
        accent_soft: Color::Rgb(0xBB, 0xFD, 0xCA),
        bg: Color::Rgb(0x0B, 0x0C, 0x16),
        card: Color::Rgb(0x18, 0x19, 0x23),
        surface: Color::Rgb(0x23, 0x24, 0x2D),
        border: Color::Rgb(0x34, 0x35, 0x3E),
        text: Color::Rgb(0xDD, 0xF7, 0xFF),
        muted: Color::Rgb(0x86, 0x95, 0x9E),
        ok: Color::Rgb(0x51, 0xE8, 0x90),
        warn: Color::Rgb(0xE6, 0xD4, 0x6E),
        err: Color::Rgb(0xD4, 0x69, 0x6D),
        rule: Color::Rgb(0x23, 0x24, 0x2D),
    },
    Palette {
        name: "osaka-jade",
        accent: Color::Rgb(0x6B, 0xA5, 0x8B),
        accent_soft: Color::Rgb(0xAE, 0xCE, 0xBF),
        bg: Color::Rgb(0x11, 0x1C, 0x18),
        card: Color::Rgb(0x1E, 0x28, 0x25),
        surface: Color::Rgb(0x29, 0x33, 0x2F),
        border: Color::Rgb(0x39, 0x43, 0x3F),
        text: Color::Rgb(0xC8, 0xCB, 0xA3),
        muted: Color::Rgb(0x9D, 0xA2, 0x83),
        ok: Color::Rgb(0x5D, 0xA3, 0x71),
        warn: Color::Rgb(0xD4, 0xB8, 0x6B),
        err: Color::Rgb(0xFF, 0x5D, 0x50),
        rule: Color::Rgb(0x29, 0x33, 0x2F),
    },
    Palette {
        name: "kanagawa",
        accent: Color::Rgb(0x82, 0x9F, 0xD9),
        accent_soft: Color::Rgb(0xBA, 0xCA, 0xEA),
        bg: Color::Rgb(0x1F, 0x1F, 0x28),
        card: Color::Rgb(0x2B, 0x2B, 0x34),
        surface: Color::Rgb(0x35, 0x35, 0x3E),
        border: Color::Rgb(0x45, 0x45, 0x4D),
        text: Color::Rgb(0xDC, 0xD7, 0xBB),
        muted: Color::Rgb(0xA9, 0xA5, 0x93),
        ok: Color::Rgb(0x88, 0xA2, 0x7D),
        warn: Color::Rgb(0xE6, 0xC3, 0x84),
        err: Color::Rgb(0xD8, 0x83, 0x85),
        rule: Color::Rgb(0x35, 0x35, 0x3E),
    },
    Palette {
        name: "nord",
        accent: Color::Rgb(0xA3, 0xBA, 0xD1),
        accent_soft: Color::Rgb(0xCC, 0xD9, 0xE6),
        bg: Color::Rgb(0x2E, 0x34, 0x40),
        card: Color::Rgb(0x39, 0x3F, 0x4B),
        surface: Color::Rgb(0x43, 0x48, 0x53),
        border: Color::Rgb(0x52, 0x57, 0x60),
        text: Color::Rgb(0xEA, 0xED, 0xF3),
        muted: Color::Rgb(0xBB, 0xBE, 0xC6),
        ok: Color::Rgb(0xA4, 0xBF, 0x8D),
        warn: Color::Rgb(0xEB, 0xCB, 0x8B),
        err: Color::Rgb(0xDB, 0xA5, 0xAA),
        rule: Color::Rgb(0x43, 0x48, 0x53),
    },
    Palette {
        name: "matte-black",
        accent: Color::Rgb(0xE6, 0x90, 0x11),
        accent_soft: Color::Rgb(0xF1, 0xC2, 0x7C),
        bg: Color::Rgb(0x12, 0x12, 0x12),
        card: Color::Rgb(0x1F, 0x1F, 0x1F),
        surface: Color::Rgb(0x2A, 0x2A, 0x2A),
        border: Color::Rgb(0x3A, 0x3A, 0x3A),
        text: Color::Rgb(0xC0, 0xC0, 0xC0),
        muted: Color::Rgb(0x97, 0x97, 0x97),
        ok: Color::Rgb(0x43, 0xC9, 0x74),
        warn: Color::Rgb(0xE5, 0xC0, 0x7B),
        err: Color::Rgb(0xD7, 0x6F, 0x6F),
        rule: Color::Rgb(0x2A, 0x2A, 0x2A),
    },
    Palette {
        name: "vantablack",
        accent: Color::Rgb(0x8F, 0x8F, 0x8F),
        accent_soft: Color::Rgb(0xC1, 0xC1, 0xC1),
        bg: Color::Rgb(0x00, 0x00, 0x00),
        card: Color::Rgb(0x0E, 0x0E, 0x0E),
        surface: Color::Rgb(0x1A, 0x1A, 0x1A),
        border: Color::Rgb(0x2B, 0x2B, 0x2B),
        text: Color::Rgb(0xFF, 0xFF, 0xFF),
        muted: Color::Rgb(0x95, 0x95, 0x95),
        ok: Color::Rgb(0x56, 0xB7, 0x79),
        warn: Color::Rgb(0xD9, 0xC3, 0x7A),
        err: Color::Rgb(0xBF, 0x69, 0x6B),
        rule: Color::Rgb(0x1A, 0x1A, 0x1A),
    },
    Palette {
        name: "ristretto",
        accent: Color::Rgb(0xF3, 0x8F, 0x72),
        accent_soft: Color::Rgb(0xF8, 0xC1, 0xB1),
        bg: Color::Rgb(0x2C, 0x25, 0x25),
        card: Color::Rgb(0x38, 0x31, 0x31),
        surface: Color::Rgb(0x41, 0x3B, 0x3B),
        border: Color::Rgb(0x50, 0x4A, 0x4A),
        text: Color::Rgb(0xE6, 0xD9, 0xDB),
        muted: Color::Rgb(0xB6, 0xAB, 0xAD),
        ok: Color::Rgb(0xAE, 0xDA, 0x79),
        warn: Color::Rgb(0xE6, 0xC1, 0x79),
        err: Color::Rgb(0xFD, 0x79, 0x91),
        rule: Color::Rgb(0x41, 0x3B, 0x3B),
    },
    Palette {
        name: "retro-82",
        accent: Color::Rgb(0xFA, 0xAB, 0x6B),
        accent_soft: Color::Rgb(0xFC, 0xD1, 0xAE),
        bg: Color::Rgb(0x05, 0x18, 0x2E),
        card: Color::Rgb(0x13, 0x25, 0x39),
        surface: Color::Rgb(0x1E, 0x2F, 0x43),
        border: Color::Rgb(0x30, 0x3F, 0x52),
        text: Color::Rgb(0xF6, 0xDC, 0xAD),
        muted: Color::Rgb(0xA6, 0x9B, 0x83),
        ok: Color::Rgb(0x43, 0xC9, 0x74),
        warn: Color::Rgb(0xE8, 0xC1, 0x70),
        err: Color::Rgb(0xF9, 0x63, 0x36),
        rule: Color::Rgb(0x1E, 0x2F, 0x43),
    },
    Palette {
        name: "flexoki-light",
        accent: Color::Rgb(0x20, 0x5C, 0xA2),
        accent_soft: Color::Rgb(0x1A, 0x4B, 0x85),
        bg: Color::Rgb(0xFF, 0xFC, 0xF0),
        card: Color::Rgb(0xF7, 0xF4, 0xE9),
        surface: Color::Rgb(0xF1, 0xEE, 0xE3),
        border: Color::Rgb(0xD6, 0xD4, 0xCA),
        text: Color::Rgb(0x10, 0x0F, 0x0F),
        muted: Color::Rgb(0x6B, 0x6A, 0x65),
        ok: Color::Rgb(0x61, 0x6F, 0x29),
        warn: Color::Rgb(0xA0, 0x6B, 0x00),
        err: Color::Rgb(0xB4, 0x42, 0x38),
        rule: Color::Rgb(0xE6, 0xE3, 0xD8),
    },
    Palette {
        name: "rose-pine",
        accent: Color::Rgb(0x40, 0x6F, 0x78),
        accent_soft: Color::Rgb(0x34, 0x5B, 0x62),
        bg: Color::Rgb(0xFA, 0xF4, 0xED),
        card: Color::Rgb(0xFD, 0xFA, 0xF7),
        surface: Color::Rgb(0xEC, 0xE7, 0xE0),
        border: Color::Rgb(0xD2, 0xCD, 0xC7),
        text: Color::Rgb(0x46, 0x42, 0x62),
        muted: Color::Rgb(0x70, 0x6B, 0x82),
        ok: Color::Rgb(0x25, 0x7B, 0x44),
        warn: Color::Rgb(0x96, 0x6E, 0x0A),
        err: Color::Rgb(0x9E, 0x57, 0x6B),
        rule: Color::Rgb(0xE1, 0xDC, 0xD5),
    },
    Palette {
        name: "catppuccin-latte",
        accent: Color::Rgb(0x1C, 0x5E, 0xE2),
        accent_soft: Color::Rgb(0x17, 0x4D, 0xB9),
        bg: Color::Rgb(0xEF, 0xF1, 0xF5),
        card: Color::Rgb(0xF8, 0xF9, 0xFA),
        surface: Color::Rgb(0xE2, 0xE4, 0xE8),
        border: Color::Rgb(0xC9, 0xCA, 0xCE),
        text: Color::Rgb(0x41, 0x44, 0x5A),
        muted: Color::Rgb(0x69, 0x6C, 0x7E),
        ok: Color::Rgb(0x31, 0x7A, 0x21),
        warn: Color::Rgb(0x9C, 0x6A, 0x0F),
        err: Color::Rgb(0xD0, 0x0F, 0x38),
        rule: Color::Rgb(0xD7, 0xD9, 0xDC),
    },
    Palette {
        name: "white",
        accent: Color::Rgb(0x67, 0x67, 0x67),
        accent_soft: Color::Rgb(0x54, 0x54, 0x54),
        bg: Color::Rgb(0xFF, 0xFF, 0xFF),
        card: Color::Rgb(0xF7, 0xF7, 0xF7),
        surface: Color::Rgb(0xF1, 0xF1, 0xF1),
        border: Color::Rgb(0xD6, 0xD6, 0xD6),
        text: Color::Rgb(0x00, 0x00, 0x00),
        muted: Color::Rgb(0x6A, 0x6A, 0x6A),
        ok: Color::Rgb(0x32, 0x75, 0x4A),
        warn: Color::Rgb(0x8A, 0x6D, 0x00),
        err: Color::Rgb(0x75, 0x32, 0x34),
        rule: Color::Rgb(0xE6, 0xE6, 0xE6),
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

/// Index of the current palette, 0-based — the picker's cursor.
pub fn current() -> usize {
    CURRENT.load(Ordering::Relaxed)
}

/// Position of the current palette, 1-based, for "3/20" in a toast.
pub fn position() -> usize {
    current() + 1
}

/// Preview the palette at `i` — the same switch as `set`, by position,
/// so the picker does not have to round-trip names.
pub fn select(i: usize) -> Option<&'static str> {
    let p = PALETTES.get(i)?;
    CURRENT.store(i, Ordering::Relaxed);
    Some(p.name)
}

/// Theme names in menu order, default first.
pub fn names() -> impl Iterator<Item = &'static str> {
    PALETTES.iter().map(|p| p.name)
}

/// The palette at `i`, without switching to it. The picker draws each
/// row's own colours, so the list is a preview even before it is walked.
pub fn at(i: usize) -> Option<&'static Palette> {
    PALETTES.get(i)
}

/// The current palette's index in `names()`.
pub fn count() -> usize {
    PALETTES.len()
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
pub fn warn() -> Style {
    Style::default().fg(palette().warn)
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
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_reads_the_current_palette() {
        let was = palette().name;
        assert_eq!(set("Catppuccin"), Some("catppuccin"));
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
        assert_eq!(palette().name, "catppuccin");
        assert_eq!(set(was), Some(was));
    }

    /// The picker steps by index, so an out-of-range one must be refused
    /// rather than wrapping onto some other theme.
    #[test]
    fn select_refuses_an_index_past_the_end() {
        let was = current();
        assert_eq!(select(count() + 5), None);
        assert_eq!(current(), was);
        assert_eq!(select(0), Some("ember"));
        assert_eq!(current(), 0);
        assert_eq!(position(), 1);
        assert_eq!(select(was), Some(palette().name));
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
        // The Omarchy set, so `/theme tokyo-night` means what it says.
        for want in [
            "tokyo-night",
            "gruvbox",
            "nord",
            "catppuccin-latte",
            "white",
        ] {
            assert!(names.contains(&want), "{want} is missing");
        }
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
