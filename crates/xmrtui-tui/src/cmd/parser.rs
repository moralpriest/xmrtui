use super::commands::{MenuItem, Parsed, UnlockModeCmd, COMMANDS};
use xmrtui_core::price;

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
