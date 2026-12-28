//! Slash-command menu: parse + fuzzy filter. No I/O, no state.
//!
//! The prompt always starts a command with `/`. Typing filters the menu;
//! Enter runs the highlighted match.

use xmrtui_core::price;

pub struct MenuItem {
    pub name: &'static str,
    pub desc: &'static str,
    /// Offered on the unlock screen too.
    pub locked_ok: bool,
}

impl MenuItem {
    /// Other spellings `/` accepts for this command. Kept here so the
    /// palette can find and name them as well as `parse` can run them.
    pub fn aliases(&self) -> &'static [&'static str] {
        match self.name {
            "rm" => &["delete"],
            "outputs" => &["coins"],
            "account" => &["acct", "accounts"],
            "local" => &["cuprate"],
            "service" => &["svc"],
            "miner" => &["mine"],
            "donate" => &["tip"],
            "connect" => &["node", "nodes"],
            "theme" => &["themes"],
            "lang" => &["language"],
            "keys" => &["viewkey", "spendkey"],
            "key-images" => &["keyimages", "key_images"],
            "contact" => &["contacts"],
            "exit" => &["quit", "q"],
            _ => &[],
        }
    }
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
        name: "rm",
        desc: "delete a wallet file — /rm <name> (asks for the password)",
        locked_ok: true,
    },
    MenuItem {
        name: "rename",
        desc: "rename a wallet file — /rename <old> <new> (asks for the password)",
        locked_ok: true,
    },
    MenuItem {
        name: "send",
        desc: "pay someone — /send [amount] [address] [from <subaddress>], /send + for several",
        locked_ok: false,
    },
    MenuItem {
        name: "sweep",
        desc: "empty an address to one address — /sweep <address> [below <xmr>] [tx <txid>] [from <subaddress>]",
        locked_ok: false,
    },
    MenuItem {
        name: "outputs",
        desc: "coins: freeze one, pick the ones a send spends — /outputs",
        locked_ok: false,
    },
    MenuItem {
        name: "account",
        desc: "accounts — /account [N | new <label> | name <label>]",
        locked_ok: false,
    },
    MenuItem {
        name: "receive",
        desc: "address + QR — /receive [new|main|N]",
        locked_ok: false,
    },
    MenuItem {
        name: "request",
        desc: "ask for an amount — /request [amount] opens the card (a)",
        locked_ok: false,
    },
    MenuItem {
        name: "swap",
        desc: "instant exchange — cyphergoat, ghostswap, or stealthex (g on /swap)",
        locked_ok: false,
    },
    MenuItem {
        name: "donate",
        desc: "tip the project — /donate [amount] (a normal send)",
        locked_ok: true,
    },
    MenuItem {
        name: "connect",
        desc: "daemons — /connect [label | url | local] (aliases: /node, /nodes)",
        locked_ok: true,
    },
    MenuItem {
        name: "local",
        desc: "the node this app can run itself — /local (state, height, log)",
        locked_ok: false,
    },
    MenuItem {
        name: "service",
        desc: "run the local node under systemd — /service [install|remove|status]",
        locked_ok: false,
    },
    MenuItem {
        name: "bootstrap",
        desc: "P2P mainnet node bootstrap over QUIC — /bootstrap [send|receive <ticket>]",
        locked_ok: true,
    },
    MenuItem {
        name: "watch",
        desc: "watch-only background payment alerts — /watch [enable [mins]|disable|status]",
        locked_ok: false,
    },
    MenuItem {
        name: "miner",
        desc: "solo-mine to this wallet — /miner [threads] (enter start/stop)",
        locked_ok: false,
    },
    MenuItem {
        name: "network",
        desc: "show / switch network — /network [mainnet|stagenet|testnet]",
        locked_ok: true,
    },
    MenuItem {
        name: "theme",
        desc: "colour scheme — /theme opens the picker, /theme <name> sets",
        locked_ok: true,
    },
    MenuItem {
        name: "lang",
        desc: "UI language — /lang [en|es|fr|de|pt|ru|zh|ja]",
        locked_ok: true,
    },
    MenuItem {
        name: "set",
        desc: "settings — /set theme|fiat|lock|sound|tor|local|swap|failover|auto-update <value>",
        locked_ok: false,
    },
    MenuItem {
        name: "tor",
        desc: "route daemons and swaps through tor — /tor [on|off|only]",
        locked_ok: true,
    },
    MenuItem {
        name: "fiat",
        desc: "quote currency — /fiat opens the list, /fiat <code|off> sets",
        locked_ok: true,
    },
    MenuItem {
        name: "sound",
        desc: "play a payment cue — /sound [receive|send]",
        locked_ok: true,
    },
    MenuItem {
        name: "stealth",
        desc: "hide amounts, balances and addresses — s",
        locked_ok: true,
    },
    MenuItem {
        name: "seed",
        desc: "show the 25-word seed again — /seed (asks for the password)",
        locked_ok: false,
    },
    MenuItem {
        name: "keys",
        desc: "export private view & spend key hex — /keys",
        locked_ok: false,
    },
    MenuItem {
        name: "key-images",
        desc: "export/import key images for watch-only accounting — /key-images export|import [path]",
        locked_ok: false,
    },
    MenuItem {
        name: "password",
        desc: "re-encrypt the wallet file — /password",
        locked_ok: false,
    },
    MenuItem {
        name: "lock",
        desc: "drop the keys, keep the wallet file — ⌃L",
        locked_ok: false,
    },
    MenuItem {
        name: "close",
        desc: "close the wallet to the wallet list — w / ⌃W",
        locked_ok: false,
    },
    MenuItem {
        name: "sort",
        desc: "activity order — /sort [date|amount|fiat|address|direction] [asc|desc]",
        locked_ok: false,
    },
    MenuItem {
        name: "fee",
        desc: "fee priority — /fee [low|normal|elevated|priority]",
        locked_ok: true,
    },
    MenuItem {
        name: "check",
        desc: "check a tx key — /check <txid> <tx key> <address>",
        locked_ok: true,
    },
    MenuItem {
        name: "note",
        desc: "note on the selected transaction — /note [text]",
        locked_ok: false,
    },
    MenuItem {
        name: "name",
        desc: "name the address on screen — /name [text] (bare clears)",
        locked_ok: false,
    },
    MenuItem {
        name: "find",
        desc: "filter activity — /find [text] (bare clears)",
        locked_ok: false,
    },
    MenuItem {
        name: "export",
        desc: "activity as CSV — /export [path]",
        locked_ok: false,
    },
    MenuItem {
        name: "backup",
        desc: "encrypted wallet copy — /backup [path]",
        locked_ok: false,
    },
    MenuItem {
        name: "copy",
        desc: "copy the address on screen (OSC52)",
        locked_ok: false,
    },
    MenuItem {
        name: "save",
        desc: "save wallet now",
        locked_ok: false,
    },
    MenuItem {
        name: "contact",
        desc: "address book — /contact [add <name> <address> | rm <name>]",
        locked_ok: false,
    },
    MenuItem {
        name: "rescan",
        desc: "re-read the chain — /rescan <height|date>",
        locked_ok: false,
    },
    MenuItem {
        name: "update",
        desc: "check for and install a newer release — /update [on|off]",
        locked_ok: true,
    },
    MenuItem {
        name: "debug",
        desc: "event log — /debug [clear]",
        locked_ok: true,
    },
    MenuItem {
        name: "exit",
        desc: "save + leave — q",
        locked_ok: true,
    },
];

pub enum Parsed {
    Send {
        amount: Option<String>,
        dest: Option<String>,
        /// `/send … from <subaddress>`: spend only from that address and
        /// return change there. Absent means the aggregate wallet.
        from: Option<String>,
        /// `/send +` opens the multi-recipient form instead of taking
        /// arguments: a batch is not a command line.
        multi: bool,
    },
    /// `/sweep <address> [below <xmr>] [tx <txid>] [from <subaddress>]`.
    /// The amount is the wallet's, not the typist's: a sweep has none to
    /// give. `tx` narrows the sweep to the outputs one transaction
    /// created; `from` narrows it to one address.
    Sweep {
        dest: String,
        below: Option<String>,
        tx: Option<String>,
        from: Option<String>,
    },
    /// A `/sweep` line of the wrong shape. Named rather than `None` so
    /// the handler can show the usage instead of "unknown command".
    SweepUsage,
    /// `/outputs`: the coin-control pane.
    Outputs,
    Account {
        action: Option<String>,
        label: Option<String>,
    },
    /// `/local`: the Cuprate node this binary can run, on its own screen.
    Local,
    /// `/update [on|off]`: check for a newer release or toggle auto-update on launch.
    Update {
        action: Option<String>,
    },
    /// `/service [install|remove|status]`: the same child, under the user's
    /// systemd instead of this process. Bare reports what is installed.
    Service {
        action: Option<String>,
    },
    /// `/bootstrap [send|receive <ticket>]`: P2P mainnet chain transfer over QUIC/UDP.
    Bootstrap {
        action: Option<String>,
        ticket: Option<String>,
    },
    /// `/watch [status|install <password-file> [mins]|remove]`: watch-only
    /// background sync and desktop payment notifications via systemd user timer.
    Watch {
        action: Option<String>,
        arg1: Option<String>,
        arg2: Option<String>,
    },
    /// `/miner [threads]`: solo mining on its own screen. An optional
    /// thread count: a bare `/miner` just opens the pane, where Enter
    /// starts and stops the search.
    MinerPool {
        addr: Option<String>,
    },
    Miner {
        threads: Option<String>,
    },
    /// `/donate [amount]`: a tip, sent through the normal review.
    Donate {
        amount: Option<String>,
    },
    Receive {
        arg: Option<String>,
    },
    /// `/request [amount]`: the receive pane's QR asks for this amount. Bare
    /// clears it, which is also how a wrong amount is undone.
    Request {
        amount: Option<String>,
    },
    Swap,
    Connect {
        arg: Option<String>,
    },
    Network {
        arg: Option<String>,
    },
    Lang {
        name: Option<String>,
    },
    Theme {
        name: Option<String>,
    },
    /// `/sound [receive|send]`: hear a cue without waiting for the event
    /// that normally plays it.
    Sound {
        cue: Option<String>,
    },
    /// `/fiat [code|name|off]`. Bare opens the list of currencies, which
    /// is the question behind typing it: what can I quote?
    Fiat {
        arg: Option<String>,
    },
    /// `/stealth [on|off]`. Bare reports the state rather than flipping
    /// it: `s` is the toggle, and a command that silently flips is how a
    /// screen ends up hidden at the wrong moment.
    Stealth {
        arg: Option<String>,
    },
    Set {
        key: String,
        value: String,
    },
    /// `/tor [on|off|only]`: the same setting as `/set tor <value>`, under
    /// the name people reach for first. The value is optional because a
    /// bare `/tor` reports the mode rather than switching it — `only`
    /// refuses clearnet daemons, and a privacy switch is not a toggle.
    Tor {
        arg: Option<String>,
    },
    /// `/sort [column] [direction]`. Both optional: a bare `/sort` steps
    /// through the columns, which is the keyboard path to what clicking a
    /// header does.
    Sort {
        key: Option<String>,
        dir: Option<String>,
    },
    /// `/fee [level]`. A level may be a word; bare `/fee` opens the
    /// picker.
    Fee {
        arg: Option<String>,
    },
    /// `/check <txid> <tx key> <address>`: verify a proof someone handed
    /// over. The triple is what `p` copies from a send.
    Check {
        txid: String,
        tx_key: String,
        address: String,
    },
    /// A `/check` line missing one of the three. Named rather than `None`
    /// so the handler can show the usage instead of "unknown command".
    CheckUsage,
    /// `/note [text]`. The whole rest of the line is the note, spaces
    /// included: prose is not an argument list.
    Note {
        text: String,
    },
    /// `/name [text]`. Prose like a note: `rent`, `gifts from mum`.
    /// Bare clears the name, which is also how a mistake is undone.
    Name {
        text: String,
    },
    /// `/find [text]`. Also prose: a note is what people search for.
    Find {
        text: String,
    },
    /// `/contact [add <name> <address> | rm <name> | list]`. The rest of
    /// the line is kept whole: a contact's name may contain spaces, and
    /// splitting it word by word would break `alice smith`.
    Contact {
        rest: String,
    },
    /// `/export [path]`. A path can contain spaces, so it is prose too.
    Export {
        path: Option<String>,
    },
    /// `/backup [path]`: an explicit copy of the encrypted wallet file.
    /// Like `/export`, the path is prose.
    Backup {
        path: Option<String>,
    },
    Copy,
    /// `/password`: re-encrypt the wallet file under a new password.
    Password,
    /// `/seed`: show the 25 words the open wallet restores from.
    Seed,
    Keys,
    /// `/key-images export [path]` or `/key-images import <path>`.
    /// The path is prose, like `/export` and `/backup`.
    KeyImages {
        action: Option<String>,
        path: Option<String>,
    },
    /// `/lock`. Same as `^L`: drop the wallet and ask for the password
    /// again.
    Lock,
    /// `/close`. Same as `^W`: drop the wallet and return to the wallet
    /// list.
    Close,
    Save,
    Rescan {
        height: Option<String>,
    },
    UnlockMode(UnlockModeCmd, Option<String>),
    /// `/rm <name>`. The name cannot be omitted: pointing at a row is not
    /// a confirmation.
    WalletDelete {
        name: Option<String>,
    },
    /// `/rename <old> <new>`.
    WalletRename {
        from: Option<String>,
        to: Option<String>,
    },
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
            // create and restore are how you get in. Once a wallet is
            // open they would replace it; /open stays to switch to
            // another existing file.
            let door = matches!(m.name, "create" | "restore");
            if unlocked {
                !door
            } else {
                m.locked_ok
            }
        })
        .filter(|m| {
            m.name.contains(&q)
                || m.aliases().iter().any(|a| a.contains(&q))
                || m.desc.to_lowercase().contains(&q)
        })
        .collect()
}

pub fn parse(input: &str) -> Option<Parsed> {
    let body = input.strip_prefix('/')?.trim();
    let mut parts = body.split_whitespace();
    let cmd = parts.next()?;
    let args: Vec<&str> = parts.collect();
    let arg = |i: usize| args.get(i).map(|s| s.to_string());
    // Everything after the command word, spacing intact: `/note` is the
    // only command whose argument is prose.
    let rest = body.get(cmd.len()..).unwrap_or("").trim_start().to_string();
    match cmd {
        "send" => {
            // `from <spec>` may lead or trail (`/send 1 <addr> from 3` or
            // `/send from 3 1 <addr>`), so a copy-pasted line works either
            // way. A dangling keyword is not a source.
            let mut from = None;
            let mut rest = args.clone();
            if let Some(pos) = rest.iter().position(|a| *a == "from") {
                if pos + 1 >= rest.len() {
                    return Some(Parsed::Send {
                        amount: None,
                        dest: None,
                        from: None,
                        multi: false,
                    });
                }
                from = Some(rest[pos + 1].to_string());
                rest.drain(pos..=pos + 1);
            }
            if rest.len() == 1 && rest[0] == "+" {
                Some(Parsed::Send {
                    amount: None,
                    dest: None,
                    from,
                    multi: true,
                })
            } else {
                // A fiat amount may be two words (`/send 50 eur <addr>`), so
                // fold the pair into one amount when it names a currency.
                let pair = (rest.len() >= 2)
                    .then(|| format!("{} {}", rest[0], rest[1]))
                    .filter(|s| price::detect_currency(s).is_some());
                let (amount, dest) = match pair {
                    Some(amount) => (Some(amount), rest.get(2).map(|s| s.to_string())),
                    None => (
                        rest.first().map(|s| s.to_string()),
                        rest.get(1).map(|s| s.to_string()),
                    ),
                };
                Some(Parsed::Send {
                    amount,
                    dest,
                    from,
                    multi: false,
                })
            }
        }
        "sweep" => {
            let Some(dest) = args.first() else {
                return Some(Parsed::SweepUsage);
            };
            let mut below = None;
            let mut tx = None;
            let mut from = None;
            let mut i = 1;
            while i < args.len() {
                match args[i] {
                    "below" if below.is_none() && i + 1 < args.len() => {
                        below = Some(args[i + 1].to_string());
                        i += 2;
                    }
                    "tx" if tx.is_none() && i + 1 < args.len() => {
                        tx = Some(args[i + 1].to_string());
                        i += 2;
                    }
                    "from" if from.is_none() && i + 1 < args.len() => {
                        from = Some(args[i + 1].to_string());
                        i += 2;
                    }
                    _ => return Some(Parsed::SweepUsage),
                }
            }
            if below.is_some() && tx.is_some() {
                return Some(Parsed::SweepUsage);
            }
            Some(Parsed::Sweep {
                dest: dest.to_string(),
                below,
                tx,
                from,
            })
        }
        "outputs" | "coins" => Some(Parsed::Outputs),
        "account" | "acct" | "accounts" => {
            let action = arg(0);
            let label = if args.len() > 1 {
                Some(args[1..].join(" "))
            } else {
                None
            };
            Some(Parsed::Account { action, label })
        }
        "local" | "cuprate" => Some(Parsed::Local),
        "service" | "svc" => Some(Parsed::Service { action: arg(0) }),
        "bootstrap" => Some(Parsed::Bootstrap {
            action: arg(0),
            ticket: arg(1),
        }),
        "watch" => Some(Parsed::Watch {
            action: arg(0),
            arg1: arg(1),
            arg2: arg(2),
        }),
        "miner" | "mine" => match args.as_slice() {
            ["pool", addr, ..] => Some(Parsed::MinerPool {
                addr: Some(addr.to_string()),
            }),
            ["pool"] => Some(Parsed::MinerPool {
                addr: Some("127.0.0.1:3333".to_string()),
            }),
            ["solo"] => Some(Parsed::MinerPool { addr: None }),
            _ => Some(Parsed::Miner { threads: arg(0) }),
        },
        "check" => match args.as_slice() {
            [txid, tx_key, address] => Some(Parsed::Check {
                txid: txid.to_string(),
                tx_key: tx_key.to_string(),
                address: address.to_string(),
            }),
            _ => Some(Parsed::CheckUsage),
        },
        "donate" | "tip" => Some(Parsed::Donate {
            amount: if rest.is_empty() { None } else { Some(rest) },
        }),
        "receive" => Some(Parsed::Receive { arg: arg(0) }),
        "request" => Some(Parsed::Request {
            amount: if rest.is_empty() { None } else { Some(rest) },
        }),
        "swap" => Some(Parsed::Swap),
        // `/nodes` is the name the unlock form's node row shows, so it
        // has to be a command: a hint nobody can type is a dead end.
        "connect" | "node" | "nodes" => Some(Parsed::Connect { arg: arg(0) }),
        "network" => Some(Parsed::Network { arg: arg(0) }),
        "theme" | "themes" => Some(Parsed::Theme { name: arg(0) }),
        "lang" | "language" => Some(Parsed::Lang { name: arg(0) }),
        "seed" => Some(Parsed::Seed),
        "keys" | "viewkey" | "spendkey" => Some(Parsed::Keys),
        "key-images" | "keyimages" | "key_images" => {
            let path = if rest.is_empty() {
                None
            } else {
                rest.split_once(char::is_whitespace)
                    .map(|(_, p)| p.trim().to_string())
                    .filter(|p| !p.is_empty())
            };
            Some(Parsed::KeyImages {
                action: arg(0),
                path,
            })
        }
        "sound" => Some(Parsed::Sound { cue: arg(0) }),
        // The whole rest of the line: a currency may be named in words
        // (`/fiat canadian dollar`), which is not an argument list.
        "fiat" => Some(Parsed::Fiat {
            arg: if rest.is_empty() { None } else { Some(rest) },
        }),
        "stealth" => Some(Parsed::Stealth { arg: arg(0) }),
        "set" => match (arg(0), arg(1)) {
            (Some(k), Some(v)) => Some(Parsed::Set { key: k, value: v }),
            _ => None,
        },
        "tor" => Some(Parsed::Tor { arg: arg(0) }),
        "sort" => match (arg(0), arg(1)) {
            // `/sort asc` — a direction on its own keeps the column.
            (Some(d), None) if matches!(d.as_str(), "asc" | "desc") => Some(Parsed::Sort {
                key: None,
                dir: Some(d),
            }),
            (k, d) => Some(Parsed::Sort { key: k, dir: d }),
        },
        "fee" => Some(Parsed::Fee { arg: arg(0) }),
        "note" => Some(Parsed::Note { text: rest }),
        "name" => Some(Parsed::Name { text: rest }),
        "find" => Some(Parsed::Find { text: rest }),
        "contact" | "contacts" => Some(Parsed::Contact { rest }),
        "export" => Some(Parsed::Export {
            path: if rest.is_empty() { None } else { Some(rest) },
        }),
        "backup" => Some(Parsed::Backup {
            path: if rest.is_empty() { None } else { Some(rest) },
        }),
        "copy" => Some(Parsed::Copy),
        "password" => Some(Parsed::Password),
        "lock" => Some(Parsed::Lock),
        "close" => Some(Parsed::Close),
        "save" => Some(Parsed::Save),
        "rescan" => Some(Parsed::Rescan { height: arg(0) }),
        "create" => Some(Parsed::UnlockMode(UnlockModeCmd::Create, None)),
        "restore" => Some(Parsed::UnlockMode(UnlockModeCmd::Restore, None)),
        "open" => Some(Parsed::UnlockMode(UnlockModeCmd::Open, arg(0))),
        "rm" | "delete" => Some(Parsed::WalletDelete { name: arg(0) }),
        "rename" => Some(Parsed::WalletRename {
            from: arg(0),
            to: arg(1),
        }),
        "update" => Some(Parsed::Update { action: arg(0) }),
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
        assert!(filter_menu("soun", false).iter().any(|m| m.name == "sound"));
        assert!(filter_menu("soun", true).iter().any(|m| m.name == "sound"));
        assert!(filter_menu("", false).iter().any(|m| m.name == "exit"));
        assert!(filter_menu("", false).iter().any(|m| m.name == "debug"));
        assert!(!filter_menu("", true).iter().any(|m| m.name == "create"));
        assert!(filter_menu("", true).iter().any(|m| m.name == "open"));
        assert!(filter_menu("", false).iter().any(|m| m.name == "open"));
        // Every alias `parse` accepts is discoverable by typing it.
        for (alias, canonical) in [
            ("delete", "rm"),
            ("coins", "outputs"),
            ("acct", "account"),
            ("accounts", "account"),
            ("cuprate", "local"),
            ("svc", "service"),
            ("mine", "miner"),
            ("tip", "donate"),
            ("node", "connect"),
            ("nodes", "connect"),
            ("themes", "theme"),
            ("language", "lang"),
            ("viewkey", "keys"),
            ("spendkey", "keys"),
            ("keyimages", "key-images"),
            ("key_images", "key-images"),
            ("contacts", "contact"),
            ("quit", "exit"),
            ("q", "exit"),
        ] {
            assert!(
                filter_menu(alias, true).iter().any(|m| m.name == canonical),
                "alias /{alias} should find /{canonical}"
            );
            assert!(parse(&format!("/{alias}")).is_some());
        }
        assert!(matches!(parse("/exit"), Some(Parsed::Quit)));
        assert!(matches!(parse("/quit"), Some(Parsed::Quit)));
        assert!(matches!(parse("/seed"), Some(Parsed::Seed)));
        assert!(matches!(parse("/lock"), Some(Parsed::Lock)));
        assert!(matches!(parse("/close"), Some(Parsed::Close)));
        assert!(filter_menu("close", true).iter().any(|m| m.name == "close"));
        assert!(!filter_menu("close", false)
            .iter()
            .any(|m| m.name == "close"));
        // Both spellings open the same coin-control pane.
        assert!(matches!(parse("/outputs"), Some(Parsed::Outputs)));
        assert!(matches!(parse("/coins"), Some(Parsed::Outputs)));
        // A proof check takes the exact triple `p` copies; a partial line
        // is a usage message, not a check missing an argument.
        match parse("/check deadbeef 11 4AdUnd").unwrap() {
            Parsed::Check {
                txid,
                tx_key,
                address,
            } => {
                assert_eq!(txid, "deadbeef");
                assert_eq!(tx_key, "11");
                assert_eq!(address, "4AdUnd");
            }
            _ => panic!("/check"),
        }
        assert!(matches!(
            parse("/check deadbeef 11"),
            Some(Parsed::CheckUsage)
        ));
        // `/miner` opens the pane; an optional count is clamped by the
        // handler, not the parser. `mine` is the same word shorter.
        assert!(matches!(
            parse("/miner"),
            Some(Parsed::Miner { threads: None })
        ));
        assert!(matches!(
            parse("/mine"),
            Some(Parsed::Miner { threads: None })
        ));
        match parse("/miner 4").unwrap() {
            Parsed::Miner { threads } => assert_eq!(threads.as_deref(), Some("4")),
            _ => panic!("/miner 4"),
        }
        assert!(filter_menu("min", true).iter().any(|m| m.name == "miner"));
        assert!(!filter_menu("min", false).iter().any(|m| m.name == "miner"));
        // The local node can be installed as a user service instead of
        // running as this app's child; a bare `/service` reports it.
        assert!(matches!(
            parse("/service"),
            Some(Parsed::Service { action: None })
        ));
        match parse("/service install").unwrap() {
            Parsed::Service { action } => assert_eq!(action.as_deref(), Some("install")),
            _ => panic!("/service install"),
        }
        assert!(matches!(
            parse("/watch"),
            Some(Parsed::Watch {
                action: None,
                arg1: None,
                arg2: None
            })
        ));
        match parse("/watch install /tmp/pw 5").unwrap() {
            Parsed::Watch { action, arg1, arg2 } => {
                assert_eq!(action.as_deref(), Some("install"));
                assert_eq!(arg1.as_deref(), Some("/tmp/pw"));
                assert_eq!(arg2.as_deref(), Some("5"));
            }
            _ => panic!("/watch install"),
        }
        assert!(filter_menu("wat", true).iter().any(|m| m.name == "watch"));
        // A donation is reachable before a wallet exists, from the palette
        // and by name, and takes the amount it is asked for.
        assert!(filter_menu("don", false).iter().any(|m| m.name == "donate"));
        assert!(matches!(
            parse("/donate"),
            Some(Parsed::Donate { amount: None })
        ));
        match parse("/tip 0.05").unwrap() {
            Parsed::Donate { amount } => assert_eq!(amount.as_deref(), Some("0.05")),
            _ => panic!("a tip with an amount"),
        }
        match parse("/donate 10 cad").unwrap() {
            Parsed::Donate { amount } => assert_eq!(amount.as_deref(), Some("10 cad")),
            _ => panic!("/donate 10 cad"),
        }
        match parse("/tip 10 us").unwrap() {
            Parsed::Donate { amount } => assert_eq!(amount.as_deref(), Some("10 us")),
            _ => panic!("/tip 10 us"),
        }
        // `/tor` is the short spelling of `/set tor`, offered on the
        // welcome screen too: choosing an onion node there is pointless
        // if Tor can only be turned on after the wallet opens.
        assert!(filter_menu("tor", false).iter().any(|m| m.name == "tor"));
        assert!(matches!(parse("/tor"), Some(Parsed::Tor { arg: None })));
        match parse("/tor off").unwrap() {
            Parsed::Tor { arg } => assert_eq!(arg.as_deref(), Some("off")),
            _ => panic!("/tor off"),
        }
        // The old spelling stays a setting, not a second command.
        assert!(matches!(parse("/set tor on"), Some(Parsed::Set { .. })));
        // The unlock form's node row names `/nodes`, so the command the
        // hint offers has to exist.
        assert!(matches!(
            parse("/nodes"),
            Some(Parsed::Connect { arg: None })
        ));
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
            parse("/rescan 2026-11-28"),
            Some(Parsed::Rescan { height: Some(_) })
        ));
        assert!(matches!(
            parse("/rescan"),
            Some(Parsed::Rescan { height: None })
        ));
        assert!(matches!(
            parse("/rm main"),
            Some(Parsed::WalletDelete { name: Some(_) })
        ));
        assert!(matches!(
            parse("/rm"),
            Some(Parsed::WalletDelete { name: None })
        ));
        match parse("/rename old new").unwrap() {
            Parsed::WalletRename { from, to } => {
                assert_eq!(from.as_deref(), Some("old"));
                assert_eq!(to.as_deref(), Some("new"));
            }
            _ => panic!("not a rename"),
        }
    }

    /// A sweep takes an address and, optionally, a dust bound — nothing
    /// else, because the amount is the wallet's to decide.
    #[test]
    fn a_sweep_is_an_address_and_an_optional_bound() {
        match parse("/sweep 4AdUnd").unwrap() {
            Parsed::Sweep {
                dest,
                below,
                tx,
                from,
            } => {
                assert_eq!(dest, "4AdUnd");
                assert_eq!(below, None);
                assert_eq!(tx, None);
                assert_eq!(from, None);
            }
            _ => panic!("/sweep"),
        }
        match parse("/sweep 4AdUnd below 0.01").unwrap() {
            Parsed::Sweep {
                dest,
                below,
                tx,
                from,
            } => {
                assert_eq!(dest, "4AdUnd");
                assert_eq!(below.as_deref(), Some("0.01"));
                assert_eq!(tx, None);
                assert_eq!(from, None);
            }
            _ => panic!("/sweep below"),
        }
        match parse("/sweep 4AdUnd tx abcd").unwrap() {
            Parsed::Sweep {
                dest,
                below,
                tx,
                from,
            } => {
                assert_eq!(dest, "4AdUnd");
                assert_eq!(below, None);
                assert_eq!(tx.as_deref(), Some("abcd"));
                assert_eq!(from, None);
            }
            _ => panic!("/sweep tx"),
        }
        match parse("/sweep 4AdUnd from 3").unwrap() {
            Parsed::Sweep { dest, from, .. } => {
                assert_eq!(dest, "4AdUnd");
                assert_eq!(from.as_deref(), Some("3"));
            }
            _ => panic!("/sweep from"),
        }
        match parse("/sweep 4AdUnd tx abcd from 1/2").unwrap() {
            Parsed::Sweep { tx, from, .. } => {
                assert_eq!(tx.as_deref(), Some("abcd"));
                assert_eq!(from.as_deref(), Some("1/2"));
            }
            _ => panic!("/sweep tx from"),
        }
        // A txid already picks the outputs; a dust bound on top of it
        // would silently be ignored.
        assert!(matches!(
            parse("/sweep 4AdUnd tx abcd below 0.01"),
            Some(Parsed::SweepUsage)
        ));
        // A repeated or dangling keyword is a usage error, not a guess.
        assert!(matches!(
            parse("/sweep 4AdUnd tx"),
            Some(Parsed::SweepUsage)
        ));
        assert!(matches!(
            parse("/sweep 4AdUnd from"),
            Some(Parsed::SweepUsage)
        ));
        assert!(matches!(
            parse("/sweep 4AdUnd tx a tx b"),
            Some(Parsed::SweepUsage)
        ));
        assert!(matches!(
            parse("/sweep 4AdUnd from 1 from 2"),
            Some(Parsed::SweepUsage)
        ));
        // Anything else is the usage line, not a sweep with a word
        // silently dropped.
        assert!(matches!(parse("/sweep"), Some(Parsed::SweepUsage)));
        assert!(matches!(
            parse("/sweep 4AdUnd 0.01"),
            Some(Parsed::SweepUsage)
        ));
        assert!(matches!(
            parse("/sweep 4AdUnd above 0.01"),
            Some(Parsed::SweepUsage)
        ));
    }

    #[test]
    fn sort_args_may_be_omitted() {
        match parse("/sort").unwrap() {
            Parsed::Sort { key, dir } => {
                assert_eq!(key, None);
                assert_eq!(dir, None);
            }
            _ => panic!("bare /sort"),
        }
        match parse("/sort amount desc").unwrap() {
            Parsed::Sort { key, dir } => {
                assert_eq!(key.as_deref(), Some("amount"));
                assert_eq!(dir.as_deref(), Some("desc"));
            }
            _ => panic!("/sort amount desc"),
        }
        // A direction alone is a direction, not a column.
        match parse("/sort asc").unwrap() {
            Parsed::Sort { key, dir } => {
                assert_eq!(key, None);
                assert_eq!(dir.as_deref(), Some("asc"));
            }
            _ => panic!("/sort asc"),
        }
    }

    #[test]
    fn a_note_is_prose_not_an_argument_list() {
        match parse("/note rent for march").unwrap() {
            Parsed::Note { text } => assert_eq!(text, "rent for march"),
            _ => panic!("/note"),
        }
        // A bare `/note` is the clear command, not a parse failure.
        match parse("/note").unwrap() {
            Parsed::Note { text } => assert!(text.is_empty()),
            _ => panic!("bare /note"),
        }
        // The command word is not repeated inside the note.
        match parse("/note  two  spaces ").unwrap() {
            Parsed::Note { text } => assert_eq!(text, "two  spaces"),
            _ => panic!("/note spacing"),
        }
    }

    #[test]
    fn find_takes_prose_and_a_bare_one_clears() {
        match parse("/find rent march").unwrap() {
            Parsed::Find { text } => assert_eq!(text, "rent march"),
            _ => panic!("/find"),
        }
        match parse("/find").unwrap() {
            Parsed::Find { text } => assert!(text.is_empty()),
            _ => panic!("bare /find"),
        }
    }

    /// A path may have spaces, so `/export` takes the rest of the line;
    /// a bare one asks for the default name.
    #[test]
    fn export_takes_a_path_with_spaces() {
        match parse("/export").unwrap() {
            Parsed::Export { path } => assert_eq!(path, None),
            _ => panic!("bare /export"),
        }
        match parse("/export ~/tax 2024.csv").unwrap() {
            Parsed::Export { path } => assert_eq!(path.as_deref(), Some("~/tax 2024.csv")),
            _ => panic!("/export path"),
        }
    }

    /// `/backup` is the same shape as `/export`: a bare one asks for the
    /// default name, and the path may contain spaces.
    #[test]
    fn backup_takes_a_path_with_spaces() {
        match parse("/backup").unwrap() {
            Parsed::Backup { path } => assert_eq!(path, None),
            _ => panic!("bare /backup"),
        }
        match parse("/backup ~/usb stick/wallet copy.xmrw").unwrap() {
            Parsed::Backup { path } => {
                assert_eq!(path.as_deref(), Some("~/usb stick/wallet copy.xmrw"))
            }
            _ => panic!("/backup path"),
        }
    }

    #[test]
    fn key_images_takes_an_action_and_optional_path() {
        match parse("/key-images").unwrap() {
            Parsed::KeyImages { action, path } => {
                assert!(action.is_none());
                assert!(path.is_none());
            }
            _ => panic!("bare /key-images"),
        }
        match parse("/key-images export").unwrap() {
            Parsed::KeyImages { action, path } => {
                assert_eq!(action.as_deref(), Some("export"));
                assert_eq!(path, None);
            }
            _ => panic!("/key-images export"),
        }
        match parse("/key-images import ~/usb stick/images.keyimages").unwrap() {
            Parsed::KeyImages { action, path } => {
                assert_eq!(action.as_deref(), Some("import"));
                assert_eq!(path.as_deref(), Some("~/usb stick/images.keyimages"));
            }
            _ => panic!("/key-images import path"),
        }
        assert!(filter_menu("key-images", true)
            .iter()
            .any(|m| m.name == "key-images"));
    }

    /// A cue can be named, so the send tick is hearable without spending.
    #[test]
    fn sound_takes_an_optional_cue() {
        match parse("/sound").unwrap() {
            Parsed::Sound { cue } => assert_eq!(cue, None),
            _ => panic!("bare /sound"),
        }
        match parse("/sound send").unwrap() {
            Parsed::Sound { cue } => assert_eq!(cue.as_deref(), Some("send")),
            _ => panic!("/sound send"),
        }
        match parse("/sound receive").unwrap() {
            Parsed::Sound { cue } => assert_eq!(cue.as_deref(), Some("receive")),
            _ => panic!("/sound receive"),
        }
    }

    /// `/password` takes no words: the current one is asked for on the
    /// card, not typed into the prompt where it would sit in the history.
    #[test]
    fn password_is_a_bare_command() {
        assert!(matches!(parse("/password"), Some(Parsed::Password)));
    }

    /// A contact's name is prose too, so `/contact` keeps the rest of
    /// the line intact and parses the words inside the handler.
    #[test]
    fn contact_takes_the_rest_of_the_line() {
        match parse("/contact add alice smith 4AdUnd").unwrap() {
            Parsed::Contact { rest } => assert_eq!(rest, "add alice smith 4AdUnd"),
            _ => panic!("contact"),
        }
        assert!(matches!(
            parse("/contact"),
            Some(Parsed::Contact { rest }) if rest.is_empty()
        ));
    }

    /// A name is prose, spaces included, and a bare `/name` clears it.
    #[test]
    fn a_name_is_the_rest_of_the_line() {
        match parse("/name gifts from mum").unwrap() {
            Parsed::Name { text } => assert_eq!(text, "gifts from mum"),
            _ => panic!("name"),
        }
        assert!(matches!(
            parse("/name"),
            Some(Parsed::Name { text }) if text.is_empty()
        ));
    }

    #[test]
    fn fee_takes_an_optional_arg() {
        match parse("/fee").unwrap() {
            Parsed::Fee { arg } => assert_eq!(arg, None),
            _ => panic!("bare /fee"),
        }
        match parse("/fee elevated").unwrap() {
            Parsed::Fee { arg } => assert_eq!(arg.as_deref(), Some("elevated")),
            _ => panic!("/fee elevated"),
        }
    }

    /// `/request` takes one amount and a bare one clears: parsing must
    /// not quietly accept a second word as an amount nobody sees.
    #[test]
    fn request_takes_an_optional_amount() {
        assert!(matches!(
            parse("/request"),
            Some(Parsed::Request { amount: None })
        ));
        match parse("/request 0.25").unwrap() {
            Parsed::Request { amount } => assert_eq!(amount.as_deref(), Some("0.25")),
            _ => panic!("/request"),
        }
        match parse("/request 10 cad").unwrap() {
            Parsed::Request { amount } => assert_eq!(amount.as_deref(), Some("10 cad")),
            _ => panic!("/request 10 cad"),
        }
        match parse("/request 10 us").unwrap() {
            Parsed::Request { amount } => assert_eq!(amount.as_deref(), Some("10 us")),
            _ => panic!("/request 10 us"),
        }
    }

    #[test]
    fn receive_takes_an_optional_arg() {
        match parse("/receive").unwrap() {
            Parsed::Receive { arg } => assert_eq!(arg, None),
            _ => panic!("bare /receive"),
        }
        match parse("/receive new").unwrap() {
            Parsed::Receive { arg } => assert_eq!(arg.as_deref(), Some("new")),
            _ => panic!("/receive new"),
        }
    }

    #[test]
    fn parse_args() {
        match parse("/send 0.5 4AGJ").unwrap() {
            Parsed::Send {
                amount,
                dest,
                from,
                multi,
            } => {
                assert_eq!(amount.as_deref(), Some("0.5"));
                assert_eq!(dest.as_deref(), Some("4AGJ"));
                assert_eq!(from, None);
                assert!(!multi, "one recipient is the plain form");
            }
            _ => panic!(),
        }
        match parse("/send 0.5 4AGJ from 3").unwrap() {
            Parsed::Send {
                amount, dest, from, ..
            } => {
                assert_eq!(amount.as_deref(), Some("0.5"));
                assert_eq!(dest.as_deref(), Some("4AGJ"));
                assert_eq!(from.as_deref(), Some("3"));
            }
            _ => panic!("trailing from"),
        }
        match parse("/send from 1/2 0.5 4AGJ").unwrap() {
            Parsed::Send {
                amount, dest, from, ..
            } => {
                assert_eq!(amount.as_deref(), Some("0.5"));
                assert_eq!(dest.as_deref(), Some("4AGJ"));
                assert_eq!(from.as_deref(), Some("1/2"));
            }
            _ => panic!("leading from"),
        }
        match parse("/send 50 eur 4AGJ").unwrap() {
            Parsed::Send {
                amount, dest, from, ..
            } => {
                assert_eq!(amount.as_deref(), Some("50 eur"));
                assert_eq!(dest.as_deref(), Some("4AGJ"));
                assert_eq!(from, None);
            }
            _ => panic!("fiat send amount"),
        }
        match parse("/send from 3 50 eur 4AGJ").unwrap() {
            Parsed::Send {
                amount, dest, from, ..
            } => {
                assert_eq!(amount.as_deref(), Some("50 eur"));
                assert_eq!(dest.as_deref(), Some("4AGJ"));
                assert_eq!(from.as_deref(), Some("3"));
            }
            _ => panic!("fiat send amount with from"),
        }
        match parse("/send 50 eur").unwrap() {
            Parsed::Send { amount, dest, .. } => {
                assert_eq!(amount.as_deref(), Some("50 eur"));
                assert_eq!(dest, None);
            }
            _ => panic!("fiat send amount only"),
        }
        // `/send +` is the only way into the batch form: a `+` cannot be
        // an amount or an address, so it is unambiguous.
        match parse("/send +").unwrap() {
            Parsed::Send {
                amount,
                dest,
                from,
                multi,
            } => {
                assert!(multi);
                assert!(amount.is_none() && dest.is_none());
                assert_eq!(from, None);
            }
            _ => panic!("bare +"),
        }
        assert!(parse("send").is_none());
        assert!(parse("/nope").is_none());
        assert!(parse("/set").is_none());
        // No argument: the arrival cue is played, not configured.
        assert!(matches!(
            parse("/sound").unwrap(),
            Parsed::Sound { cue: None }
        ));
        // Bare opens the list; a currency may be named in words, so the
        // whole rest of the line is the argument.
        assert!(matches!(
            parse("/fiat").unwrap(),
            Parsed::Fiat { arg: None }
        ));
        match parse("/fiat  canadian dollar ").unwrap() {
            Parsed::Fiat { arg } => {
                assert_eq!(arg.as_deref(), Some("canadian dollar"));
            }
            _ => panic!("fiat"),
        }
        // Stealth takes one word, and bare asks instead of flipping.
        assert!(matches!(
            parse("/stealth").unwrap(),
            Parsed::Stealth { arg: None }
        ));
        match parse("/stealth off").unwrap() {
            Parsed::Stealth { arg } => assert_eq!(arg.as_deref(), Some("off")),
            _ => panic!("stealth"),
        }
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
