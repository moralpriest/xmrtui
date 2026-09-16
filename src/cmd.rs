//! Slash-command menu: parse + fuzzy filter. No I/O, no state.
//!
//! The prompt always starts a command with `/`. Typing filters the menu;
//! Enter runs the highlighted match.

pub struct MenuItem {
    pub name: &'static str,
    pub desc: &'static str,
    /// Offered on the unlock screen too.
    pub locked_ok: bool,
}

pub const COMMANDS: &[MenuItem] = &[
    MenuItem {
        name: "send",
        desc: "pay someone — /send [amount] [address]",
        locked_ok: false,
    },
    MenuItem {
        name: "receive",
        desc: "show address + QR",
        locked_ok: false,
    },
    MenuItem {
        name: "swap",
        desc: "instant exchange via trocador",
        locked_ok: false,
    },
    MenuItem {
        name: "connect",
        desc: "daemon — /connect [label | url | local] (alias: /node)",
        locked_ok: true,
    },
    MenuItem {
        name: "network",
        desc: "show / switch network — /network [mainnet|stagenet|testnet]",
        locked_ok: true,
    },
    MenuItem {
        name: "set",
        desc: "settings — /set key|markup <value>",
        locked_ok: false,
    },
    MenuItem {
        name: "copy",
        desc: "copy main address (OSC52)",
        locked_ok: false,
    },
    MenuItem {
        name: "save",
        desc: "save wallet now",
        locked_ok: false,
    },
    MenuItem {
        name: "create",
        desc: "new wallet (unlock screen)",
        locked_ok: true,
    },
    MenuItem {
        name: "restore",
        desc: "restore from seed (unlock screen)",
        locked_ok: true,
    },
    MenuItem {
        name: "open",
        desc: "open wallet file (unlock screen)",
        locked_ok: true,
    },
    MenuItem {
        name: "quit",
        desc: "save + exit",
        locked_ok: true,
    },
];

pub enum Parsed {
    Send {
        amount: Option<String>,
        dest: Option<String>,
    },
    Receive,
    Swap,
    Connect {
        arg: Option<String>,
    },
    Network {
        arg: Option<String>,
    },
    Set {
        key: String,
        value: String,
    },
    Copy,
    Save,
    UnlockMode(UnlockModeCmd),
    Quit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UnlockModeCmd {
    Create,
    Restore,
    Open,
}

/// Substring filter over name + description.
pub fn filter_menu<'a>(query: &str, unlocked: bool) -> Vec<&'a MenuItem> {
    let q = query.to_lowercase();
    COMMANDS
        .iter()
        .filter(|m| unlocked || m.locked_ok)
        .filter(|m| m.name.contains(&q) || m.desc.to_lowercase().contains(&q))
        .collect()
}

pub fn parse(input: &str) -> Option<Parsed> {
    let body = input.strip_prefix('/')?.trim();
    let mut parts = body.split_whitespace();
    let cmd = parts.next()?;
    let args: Vec<&str> = parts.collect();
    let arg = |i: usize| args.get(i).map(|s| s.to_string());
    match cmd {
        "send" => Some(Parsed::Send {
            amount: arg(0),
            dest: arg(1),
        }),
        "receive" => Some(Parsed::Receive),
        "swap" => Some(Parsed::Swap),
        "connect" | "node" => Some(Parsed::Connect { arg: arg(0) }),
        "network" => Some(Parsed::Network { arg: arg(0) }),
        "set" => match (arg(0), arg(1)) {
            (Some(k), Some(v)) => Some(Parsed::Set { key: k, value: v }),
            _ => None,
        },
        "copy" => Some(Parsed::Copy),
        "save" => Some(Parsed::Save),
        "create" => Some(Parsed::UnlockMode(UnlockModeCmd::Create)),
        "restore" => Some(Parsed::UnlockMode(UnlockModeCmd::Restore)),
        "open" => Some(Parsed::UnlockMode(UnlockModeCmd::Open)),
        "quit" | "q" | "exit" => Some(Parsed::Quit),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_filters() {
        assert!(filter_menu("se", true).iter().any(|m| m.name == "send"));
        assert!(filter_menu("se", true).iter().any(|m| m.name == "set"));
        assert!(!filter_menu("se", false).iter().any(|m| m.name == "send"));
        assert!(filter_menu("", false).iter().any(|m| m.name == "quit"));
    }

    #[test]
    fn parse_args() {
        match parse("/send 0.5 4AGJ").unwrap() {
            Parsed::Send { amount, dest } => {
                assert_eq!(amount.as_deref(), Some("0.5"));
                assert_eq!(dest.as_deref(), Some("4AGJ"));
            }
            _ => panic!(),
        }
        assert!(parse("send").is_none());
        assert!(parse("/nope").is_none());
        assert!(parse("/set").is_none());
    }
}
