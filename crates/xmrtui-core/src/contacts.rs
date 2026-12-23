//! Address book: names for the addresses you pay.
//!
//! One row per contact in `~/.xmrtui/contacts`, tab separated:
//!
//! ```text
//! mainnet<TAB>rent<TAB>44AFFq5…
//! ```
//!
//! The network is part of the row because the same name on another chain
//! is a different address, and a mainnet address handed to a stagenet
//! wallet is money sent nowhere. Reads skip a malformed line instead of
//! failing the list: a hand-edited file should cost one contact, not all
//! of them.

use std::path::{Path, PathBuf};

use monero_address::Network;

use crate::wallet;

/// Longest name accepted. Names share a picker row with an address, and
/// a paragraph there is a name that cannot be checked against its address.
pub const NAME_MAX: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contact {
    pub name: String,
    pub address: String,
}

pub fn path() -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xmrtui")
        .join("contacts")
}

pub fn network_name(network: Network) -> &'static str {
    match network {
        Network::Mainnet => "mainnet",
        Network::Stagenet => "stagenet",
        Network::Testnet => "testnet",
    }
}

fn network_from_name(s: &str) -> Option<Network> {
    match s {
        "mainnet" => Some(Network::Mainnet),
        "stagenet" => Some(Network::Stagenet),
        "testnet" => Some(Network::Testnet),
        _ => None,
    }
}

/// Contacts saved for `network`, in the order the file holds them.
pub fn load(network: Network) -> Vec<Contact> {
    load_in(&path(), network)
}

/// Save `name` → `address` for `network`.
///
/// Refused: a blank name, one with a tab or newline (the file's own
/// separators), one already used on this network, and an address that
/// does not parse for this network. The address is stored as typed
/// (trimmed) so the row shows what the sender checked.
pub fn add(network: Network, name: &str, address: &str) -> Result<Contact, String> {
    let path = path();
    add_in(&path, network, name, address)
}

/// Forget `name` on `network`. Returns the contact that was removed.
pub fn remove(network: Network, name: &str) -> Result<Contact, String> {
    remove_in(&path(), network, name)
}

/// The contact saved under `name` on this network, if any.
pub fn find(network: Network, name: &str) -> Option<Contact> {
    load(network)
        .into_iter()
        .find(|c| c.name.eq_ignore_ascii_case(name.trim()))
}

fn load_in(path: &Path, network: Network) -> Vec<Contact> {
    load_all(path)
        .into_iter()
        .filter(|(n, _)| *n == network)
        .map(|(_, c)| c)
        .collect()
}

fn load_all(path: &Path) -> Vec<(Network, Contact)> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let mut parts = line.trim_end_matches('\r').split('\t');
        let (Some(net), Some(name), Some(address), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Some(network) = network_from_name(net) else {
            continue;
        };
        let name = name.trim();
        let address = address.trim();
        if name.is_empty() || address.is_empty() {
            continue;
        }
        out.push((
            network,
            Contact {
                name: name.to_string(),
                address: address.to_string(),
            },
        ));
    }
    out
}

fn add_in(path: &Path, network: Network, name: &str, address: &str) -> Result<Contact, String> {
    let name = clean_name(name)?;
    let address = address.trim();
    if !wallet::addr_valid(network, address) {
        return Err(format!(
            "not a {} address: {}…",
            network_name(network),
            address.chars().take(12).collect::<String>()
        ));
    }
    let mut all = load_all(path);
    if all
        .iter()
        .any(|(n, c)| *n == network && c.name.eq_ignore_ascii_case(&name))
    {
        return Err(format!(
            "a contact named {name} is already saved — /contact rm {name} first"
        ));
    }
    let contact = Contact {
        name,
        address: address.to_string(),
    };
    all.push((network, contact.clone()));
    save_all(path, &all)?;
    Ok(contact)
}

fn remove_in(path: &Path, network: Network, name: &str) -> Result<Contact, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("usage: /contact rm <name>".to_string());
    }
    let mut all = load_all(path);
    let at = all
        .iter()
        .position(|(n, c)| *n == network && c.name.eq_ignore_ascii_case(name));
    let Some(at) = at else {
        return Err(format!("no contact named {name}"));
    };
    let (_, contact) = all.remove(at);
    save_all(path, &all)?;
    Ok(contact)
}

/// Trim, refuse the file's separators and cap the length. A name is
/// printed on one line next to an address, so both of those matter more
/// than the name's freedom.
fn clean_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("a contact needs a name".to_string());
    }
    if name.chars().any(|c| c == '\t' || c == '\n' || c == '\r') {
        return Err("a name cannot contain tabs or newlines".to_string());
    }
    let count = name.chars().count();
    if count > NAME_MAX {
        return Err(format!("a name is at most {NAME_MAX} characters"));
    }
    Ok(name.to_string())
}

fn save_all(path: &Path, rows: &[(Network, Contact)]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("contacts dir: {e}"))?;
    }
    let mut text = String::new();
    for (network, contact) in rows {
        text.push_str(network_name(*network));
        text.push('\t');
        text.push_str(&contact.name);
        text.push('\t');
        text.push_str(&contact.address);
        text.push('\n');
    }
    let mut suffix = [0u8; 8];
    use rand_core::RngCore as _;
    rand_core::OsRng.fill_bytes(&mut suffix);
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(
        ".tmp.{}.{}",
        std::process::id(),
        hex::encode(suffix)
    ));
    let tmp = PathBuf::from(name);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let result = (|| -> Result<(), String> {
        use std::io::Write as _;
        let mut file = opts.open(&tmp).map_err(|e| format!("contacts: {e}"))?;
        file.write_all(text.as_bytes())
            .map_err(|e| format!("contacts: {e}"))?;
        file.sync_all().map_err(|e| format!("contacts sync: {e}"))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("contacts rename: {e}"))?;
        if let Some(dir) = path.parent() {
            std::fs::File::open(dir)
                .and_then(|f| f.sync_all())
                .map_err(|e| format!("contacts directory sync: {e}"))?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADDRESS: &str =
        "42zWsfoYWfh2Fsd5td3WM6g7xJL8xrdiAhhHK6YMxv373gh4z3w936r3cABACqN5ctVyMHWGwv6sagoBjqie3KB386epyCY";

    fn tmp(tag: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "xmrtui-contacts-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ))
            .join("contacts")
    }

    #[test]
    fn a_contact_survives_a_reopen_and_stays_on_its_network() {
        let path = tmp("roundtrip");
        let c = add_in(&path, Network::Mainnet, "rent", ADDRESS).expect("add");
        assert_eq!(c.address, ADDRESS);
        assert_eq!(load_in(&path, Network::Mainnet), vec![c.clone()]);
        assert!(load_in(&path, Network::Stagenet).is_empty(), "per network");
        // A name is a label, not case: the same name in capitals is the
        // same contact.
        assert!(add_in(&path, Network::Mainnet, "Rent", ADDRESS).is_err());
        assert_eq!(find_in(&path, Network::Mainnet, "RENT"), Some(c));
    }

    #[test]
    fn names_may_hold_spaces_but_not_the_files_separators() {
        let path = tmp("names");
        add_in(&path, Network::Mainnet, "alice smith", ADDRESS).expect("spaces");
        assert!(add_in(&path, Network::Mainnet, "tab\tname", ADDRESS).is_err());
        assert!(add_in(&path, Network::Mainnet, "line\nname", ADDRESS).is_err());
        assert!(add_in(&path, Network::Mainnet, "   ", ADDRESS).is_err());
        let long = "x".repeat(NAME_MAX + 1);
        assert!(add_in(&path, Network::Mainnet, &long, ADDRESS).is_err());
    }

    #[test]
    fn a_typo_is_refused_at_add_time() {
        let path = tmp("typo");
        assert!(add_in(&path, Network::Mainnet, "rent", "not an address").is_err());
        // A mainnet address is not a stagenet one.
        assert!(add_in(&path, Network::Stagenet, "rent", ADDRESS).is_err());
        assert!(load_in(&path, Network::Mainnet).is_empty());
    }

    /// A hand-edited or truncated line costs that row, not the file.
    #[test]
    fn a_bad_line_does_not_hide_the_good_ones() {
        let path = tmp("badline");
        add_in(&path, Network::Mainnet, "rent", ADDRESS).expect("add");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{text}garbage\n\ntestnet\thalf a row\n")).unwrap();
        assert_eq!(load_in(&path, Network::Mainnet).len(), 1);
    }

    #[test]
    fn removing_a_contact_leaves_the_other_networks_alone() {
        let path = tmp("remove");
        add_in(&path, Network::Mainnet, "rent", ADDRESS).expect("mainnet");
        add_in(&path, Network::Stagenet, "rent", ADDRESS).ok();
        let gone = remove_in(&path, Network::Mainnet, "RENT").expect("remove");
        assert_eq!(gone.name, "rent");
        assert!(load_in(&path, Network::Mainnet).is_empty());
        assert!(remove_in(&path, Network::Mainnet, "rent").is_err());
    }

    fn find_in(path: &Path, network: Network, name: &str) -> Option<Contact> {
        load_in(path, network)
            .into_iter()
            .find(|c| c.name.eq_ignore_ascii_case(name.trim()))
    }
}
