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
