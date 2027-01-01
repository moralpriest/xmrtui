//! Lightweight runtime internationalization for xmrtui.
//!
//! Reads the active language through an `AtomicUsize` on every draw (matching
//! `theme.rs`), so `/lang <code|name>` re-labels the running TUI immediately.

use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En = 0,
    Es = 1,
    Fr = 2,
    De = 3,
    Pt = 4,
    Ru = 5,
    Zh = 6,
    Ja = 7,
}

pub const ALL: &[Lang] = &[
    Lang::En,
    Lang::Es,
    Lang::Fr,
    Lang::De,
    Lang::Pt,
    Lang::Ru,
    Lang::Zh,
    Lang::Ja,
];

static CURRENT: AtomicUsize = AtomicUsize::new(0);

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
            Lang::Fr => "fr",
            Lang::De => "de",
            Lang::Pt => "pt",
            Lang::Ru => "ru",
            Lang::Zh => "zh",
            Lang::Ja => "ja",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Es => "Español",
            Lang::Fr => "Français",
            Lang::De => "Deutsch",
            Lang::Pt => "Português",
            Lang::Ru => "Русский",
            Lang::Zh => "中文",
            Lang::Ja => "日本語",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "en" | "english" => Some(Lang::En),
            "es" | "spanish" | "español" | "espanol" => Some(Lang::Es),
            "fr" | "french" | "français" | "francais" => Some(Lang::Fr),
            "de" | "german" | "deutsch" => Some(Lang::De),
            "pt" | "portuguese" | "português" | "portugues" => Some(Lang::Pt),
            "ru" | "russian" | "русский" => Some(Lang::Ru),
            "zh" | "cn" | "chinese" | "中文" => Some(Lang::Zh),
            "ja" | "jp" | "japanese" | "日本語" => Some(Lang::Ja),
            _ => None,
        }
    }
}

pub fn current() -> Lang {
    let idx = CURRENT.load(Ordering::Relaxed);
    ALL.get(idx).copied().unwrap_or(Lang::En)
}

pub fn set(lang: Lang) {
    CURRENT.store(lang as usize, Ordering::Relaxed);
}

fn lang_file() -> Option<std::path::PathBuf> {
    let home = xmrtui_core::home_dir()?;
    Some(home.join(".xmrtui").join("lang"))
}

/// Load the saved UI language from `~/.xmrtui/lang` if present.
pub fn load_saved() {
    let Some(path) = lang_file() else {
        return;
    };
    if let Ok(raw) = std::fs::read_to_string(path) {
        if let Some(lang) = Lang::parse(&raw) {
            set(lang);
        }
    }
}

/// Persist the current UI language to `~/.xmrtui/lang`.
pub fn save_current() {
    let Some(path) = lang_file() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, format!("{}\n", current().code()));
}

/// Look up a UI string in the currently active language.
pub fn t(key: &str) -> &'static str {
    t_for(current(), key)
}

mod translations;
pub(crate) use translations::t_for;
use translations::STRINGS;

/// `format!` for a translated template. Only positional `{}` holes are
/// filled, in order — the templates in [`STRINGS`] use no other form.
#[macro_export]
macro_rules! trf {
    ($key:expr $(, $arg:expr)* $(,)?) => {{
        let mut out = $crate::i18n::tr($key).to_string();
        $(
            let value = ::std::format!("{}", $arg);
            if let Some(pos) = out.find("{}") {
                out.replace_range(pos..pos + 2, &value);
            }
        )*
        out
    }};
}

/// Translate an English UI string into the active language.
///
/// English text is the key: a string with no row falls back to the
/// English original, so a missed label never renders empty.
pub fn tr(text: &'static str) -> &'static str {
    tr_for(current(), text)
}

/// Translate a stored string (a status message, say) by its value.
///
/// Unlike [`tr`] the text need not be a literal, so it works for the
/// messages that arrive from a worker thread. Error text with no row
/// falls back to itself unchanged.
pub fn tr_str(text: &str) -> &str {
    if current() == Lang::En {
        return text;
    }
    let i = current() as usize - 1;
    STRINGS
        .iter()
        .find(|(en, _)| *en == text)
        .map(|(_, t)| t[i])
        .unwrap_or(text)
}

fn tr_for(lang: Lang, text: &'static str) -> &'static str {
    if lang == Lang::En {
        return text;
    }
    let i = lang as usize - 1;
    STRINGS
        .iter()
        .find(|(en, _)| *en == text)
        .map(|(_, t)| t[i])
        .unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_languages_parse_and_have_translations() {
        let keys = [
            "tab.wallet",
            "tab.send",
            "tab.receive",
            "tab.swap",
            "tab.outputs",
            "tab.node",
            "tab.local",
            "tab.miner",
            "card.wallet",
            "card.address",
            "card.activity",
            "card.send",
            "card.receive",
            "card.swap",
            "card.outputs",
            "card.node",
            "card.miner",
            "card.language",
            "card.themes",
            "card.fee",
            "card.network",
            "hero.available",
            "hero.unlocked",
            "status.up_to_date",
            "status.syncing",
            "status.connecting",
            "status.offline",
            "status.no_daemon",
            "field.sell",
            "field.buy",
            "field.sell_amount",
            "field.receive_to",
            "field.mode",
            "field.threads",
            "field.workers",
            "field.dev_fee",
            "field.height",
            "field.difficulty",
            "field.reward",
        ];
        for &lang in ALL {
            assert_eq!(Lang::parse(lang.code()), Some(lang));
            assert_eq!(Lang::parse(lang.name()), Some(lang));
            for k in keys {
                assert!(!t_for(lang, k).is_empty(), "missing {k} for {:?}", lang);
            }
            for (en, _) in STRINGS {
                assert!(
                    !tr_for(lang, en).is_empty(),
                    "missing translation for {en:?} in {lang:?}"
                );
            }
        }
    }

    #[test]
    fn english_text_switches_language_and_unknown_text_falls_back() {
        assert_eq!(tr_for(Lang::Es, "synced"), "sincronizado");
        assert_eq!(tr_for(Lang::Ja, "no address yet"), "アドレス未作成");
        assert_eq!(tr_for(Lang::En, "synced"), "synced");
        assert_eq!(tr_for(Lang::Fr, "not in the table"), "not in the table");
    }

    #[test]
    fn every_row_fills_every_language() {
        for (en, row) in STRINGS {
            for (i, cell) in row.iter().enumerate() {
                assert!(!cell.is_empty(), "{en:?} missing language #{i}");
            }
        }
    }
}
