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
        name: "create",
        desc: "new wallet",
        locked_ok: true,
    },
    MenuItem {
        name: "restore",
        desc: "restore from seed",
        locked_ok: true,
    },
    MenuItem {
        name: "open",
        desc: "open wallet file — /open [name]",
        locked_ok: true,
    },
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
        name: "theme",
        desc: "colour scheme — /theme steps, /theme <name> picks, /theme all lists",
        locked_ok: true,
    },
    MenuItem {
        name: "set",
        desc: "settings — /set key|markup|theme <value>",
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
        name: "rescan",
        desc: "re-read the chain — /rescan <height>",
        locked_ok: false,
    },
    MenuItem {
        name: "debug",
        desc: "event log — /debug [clear]",
        locked_ok: true,
    },
    MenuItem {
        name: "exit",
        desc: "save + leave",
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
    Theme {
        name: Option<String>,
    },
    Set {
        key: String,
        value: String,
    },
    Copy,
    Save,
    Rescan {
        height: Option<String>,
    },
    UnlockMode(UnlockModeCmd, Option<String>),
    Debug {
        clear: bool,
    },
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
        .filter(|m| {
            // create/restore/open are how you get in. Once a wallet is
            // open they are not a feature, so they leave the palette.
            let door = matches!(m.name, "create" | "restore" | "open");
            if unlocked {
                !door
            } else {
                m.locked_ok
            }
        })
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
        "theme" | "themes" => Some(Parsed::Theme { name: arg(0) }),
        "set" => match (arg(0), arg(1)) {
            (Some(k), Some(v)) => Some(Parsed::Set { key: k, value: v }),
            _ => None,
        },
        "copy" => Some(Parsed::Copy),
        "save" => Some(Parsed::Save),
        "rescan" => Some(Parsed::Rescan { height: arg(0) }),
        "create" => Some(Parsed::UnlockMode(UnlockModeCmd::Create, None)),
        "restore" => Some(Parsed::UnlockMode(UnlockModeCmd::Restore, None)),
        "open" => Some(Parsed::UnlockMode(UnlockModeCmd::Open, arg(0))),
        "debug" => Some(Parsed::Debug {
            clear: arg(0).as_deref() == Some("clear"),
        }),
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
        assert!(filter_menu("", false).iter().any(|m| m.name == "exit"));
        assert!(filter_menu("", false).iter().any(|m| m.name == "debug"));
        assert!(!filter_menu("", true).iter().any(|m| m.name == "create"));
        assert!(matches!(parse("/exit"), Some(Parsed::Quit)));
        assert!(matches!(
            parse("/debug clear"),
            Some(Parsed::Debug { clear: true })
        ));
        assert!(matches!(
            parse("/open main"),
            Some(Parsed::UnlockMode(UnlockModeCmd::Open, Some(_)))
        ));
        assert!(matches!(
            parse("/rescan 3598592"),
            Some(Parsed::Rescan { height: Some(_) })
        ));
        assert!(matches!(
            parse("/rescan"),
            Some(Parsed::Rescan { height: None })
        ));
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
        // Both spellings land on the same command; no argument means step.
        for line in ["/theme", "/themes"] {
            match parse(line).expect(line) {
                Parsed::Theme { name } => assert_eq!(name, None),
                _ => panic!("{line} is not a theme command"),
            }
        }
        match parse("/theme gruvbox").unwrap() {
            Parsed::Theme { name } => assert_eq!(name.as_deref(), Some("gruvbox")),
            _ => panic!(),
        }
    }
}
