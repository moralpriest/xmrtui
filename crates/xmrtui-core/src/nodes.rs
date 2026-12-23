//! Curated remote daemons, one per named operator.
//!
//! Feather's clearnet list, trimmed to operators with a reputation.
//! Hardcoded on purpose: a static list can't silently change under the
//! user the way a live crawl (monero.fail) can — and monero.fail itself
//! warns chain-analysis nodes may sit in its dump.
//!
//! Mainnet also has four `.onion` operators, each checked against a real
//! Tor before being listed; they need `/set tor on` (or `only`). No i2p.
//! No latency probe in v1: connecting *is* the check (`get_info` runs on
//! connect).

use monero_address::Network;

pub struct Remote {
    pub label: &'static str,
    /// host:port, no scheme. http is implied (see [`Remote::url`]).
    pub host: &'static str,
}

/// Menu index -> network. The unlock screen and the live address checks
/// both need it, so it lives next to the per-network node lists.
pub fn network_of(idx: usize) -> Network {
    [Network::Mainnet, Network::Stagenet, Network::Testnet][idx.min(2)]
}

impl Remote {
    pub fn url(&self) -> String {
        format!("http://{}", self.host)
    }

    /// Reachable only through Tor.
    pub fn onion(&self) -> bool {
        self.host.to_lowercase().ends_with(".onion") || self.host.to_lowercase().contains(".onion:")
    }
}

const MAINNET: &[Remote] = &[
    Remote {
        label: "localhost",
        host: "127.0.0.1:18081",
    },
    Remote {
        label: "seth",
        host: "node.sethforprivacy.com:18089",
    },
    Remote {
        label: "cake",
        host: "xmr-node.cakewallet.com:18081",
    },
    Remote {
        label: "monerodevs",
        host: "node.monerodevs.org:18089",
    },
    Remote {
        label: "monerodevs-2",
        host: "node2.monerodevs.org:18089",
    },
    Remote {
        label: "rucknium",
        host: "rucknium.me:18081",
    },
    Remote {
        label: "stormycloud",
        host: "xmr.stormycloud.org:18089",
    },
    Remote {
        label: "monerolove",
        host: "node3-us.monero.love:18081",
    },
    Remote {
        label: "ravfx",
        host: "ravfx.its-a-node.org:18081",
    },
    // Verified through Tor on 2026-11-30. No clearnet twin for unredacted
    // or monero.one; stormycloud's is listed above.
    Remote {
        label: "stormycloud-tor",
        host: "a6orjo6aiotog3njppja5jwnd3rexzfjiejxnojvw74p3kma45fundid.onion:18089",
    },
    Remote {
        label: "unredacted-tor",
        host: "fz2lbxvjob6ifeonngaep2xvf2ypxjjn23i3ncblcxjreovev56ubyyd.onion:18089",
    },
    Remote {
        label: "monero.one-us",
        host: "5tvl5acn3sm7id4gzc4mj6n7lrwlyrhssr2r57zkxk6eugxwix4ze4qd.onion:18089",
    },
    Remote {
        label: "monero.one-eu",
        host: "zu3oyzi45x3ul24sncs4245nlpz76jzizm36tvrkfvq2r33azzjv5syd.onion:18089",
    },
];

const STAGENET: &[Remote] = &[
    Remote {
        label: "localhost",
        host: "127.0.0.1:38081",
    },
    Remote {
        label: "seth",
        host: "node.sethforprivacy.com:38089",
    },
    Remote {
        label: "boldsuck",
        host: "xmr-lux.boldsuck.org:38081",
    },
];

const TESTNET: &[Remote] = &[
    Remote {
        label: "localhost",
        host: "127.0.0.1:28081",
    },
    Remote {
        label: "seth",
        host: "node.sethforprivacy.com:28089",
    },
];

/// 0 = mainnet, 1 = stagenet, else testnet (mirrors `network_idx`).
pub fn for_network_idx(idx: usize) -> &'static [Remote] {
    match idx {
        1 => STAGENET,
        2 => TESTNET,
        _ => MAINNET,
    }
}

/// A short column tag for a network. The list is grouped by network and
/// the pane has one screen for all of them, so the tag has to fit beside
/// a host without taking the room `stormycloud-tor` needs.
pub fn short_name(idx: usize) -> &'static str {
    match idx {
        1 => "stage",
        2 => "test",
        _ => "main",
    }
}

/// The network's name as the pane's title says it.
pub fn name(idx: usize) -> &'static str {
    match idx {
        1 => "stagenet",
        2 => "testnet",
        _ => "mainnet",
    }
}

/// Every curated node, paired with the network it belongs to, the open
/// network's rows first — or one network's rows alone when `only` names
/// it.
///
/// A stagenet host is meaningless on mainnet, but the catalogue is worth
/// seeing whole: a pick that is not offered on this network should say so
/// rather than look like it does not exist. Keeping the current list at
/// the top means the highlight still starts on the node it started on
/// before the other networks were listed.
pub fn all(current: usize, only: Option<usize>) -> impl Iterator<Item = (usize, &'static Remote)> {
    let cur = if current > 2 { 0 } else { current };
    let nets: Vec<usize> = match only {
        Some(idx) => vec![if idx > 2 { 0 } else { idx }],
        None => std::iter::once(cur)
            .chain((0..3).filter(move |i| *i != cur))
            .collect(),
    };
    nets.into_iter()
        .flat_map(|idx| for_network_idx(idx).iter().map(move |r| (idx, r)))
}

/// Resolve `/node` input: operator label, hostname fragment, or URL.
/// Explicit URLs (`://`) pass through unchanged; bare `host[:port]` gets
/// `http://` (default port `:18081`). Empty input returns `""`.
pub fn resolve(network_idx: usize, s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let q = trimmed.to_lowercase();
    if q.contains("://") {
        return trimmed.to_string();
    }
    for r in for_network_idx(network_idx) {
        if r.label.contains(&q) || r.host.contains(&q) {
            return r.url();
        }
    }
    if q.contains(':') {
        return format!("http://{trimmed}");
    }
    format!("http://{trimmed}:18081")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn curated_lists_sane() {
        assert!(for_network_idx(0).len() >= 5);
        assert!(for_network_idx(1).iter().any(|r| r.label == "seth"));
        assert!(!for_network_idx(9).is_empty()); // unknown idx → mainnet
        assert!(for_network_idx(0)[0].label == "localhost");
    }

    #[test]
    fn onion_rows_marked_and_mainnet_only() {
        let onion: Vec<&Remote> = for_network_idx(0).iter().filter(|r| r.onion()).collect();
        assert_eq!(onion.len(), 4, "mainnet onion rows");
        assert!(onion.iter().all(|r| r.url().starts_with("http://")));
        assert!(onion.iter().all(|r| r.url().ends_with(".onion:18089")));
        assert!(!for_network_idx(0)[0].onion(), "localhost is clearnet");
    }

    #[test]
    fn every_network_is_listed_current_first() {
        let nets: Vec<usize> = all(1, None).map(|(idx, _)| idx).collect();
        assert_eq!(nets[0..3], [1, 1, 1], "stagenet rows come first");
        assert_eq!(nets.len(), STAGENET.len() + MAINNET.len() + TESTNET.len());
        assert!(all(1, None).any(|(idx, r)| idx == 0 && r.label == "stormycloud-tor"));
        assert!(all(2, None).any(|(idx, r)| idx == 1 && r.host.contains("38081")));
        // An out-of-range current network lists mainnet first, like
        // `for_network_idx` does.
        assert_eq!(all(9, None).next().map(|(idx, _)| idx), Some(0));
    }

    #[test]
    fn a_filter_leaves_one_network_alone() {
        for idx in 0..3 {
            let rows: Vec<(usize, &'static Remote)> = all(0, Some(idx)).collect();
            assert!(rows.iter().all(|(net, _)| *net == idx), "{idx} only");
            assert_eq!(rows.len(), for_network_idx(idx).len());
        }
        // The filter does not depend on which network is open, and an
        // out-of-range one reads mainnet rather than nothing.
        assert_eq!(all(0, Some(2)).count(), TESTNET.len());
        assert_eq!(all(1, Some(9)).next().map(|(idx, _)| idx), Some(0));
    }

    #[test]
    fn short_names_fit_the_column() {
        assert_eq!(
            (0..3).map(short_name).collect::<Vec<_>>(),
            ["main", "stage", "test"]
        );
        assert_eq!(short_name(9), "main", "an unknown index reads mainnet");
        assert_eq!(
            (0..3).map(name).collect::<Vec<_>>(),
            ["mainnet", "stagenet", "testnet"]
        );
        assert_eq!(name(9), "mainnet");
    }

    #[test]
    fn resolve_labels_urls_bare() {
        assert_eq!(resolve(0, ""), "");
        assert_eq!(resolve(0, "   "), "");
        assert_eq!(resolve(0, "seth"), "http://node.sethforprivacy.com:18089");
        assert_eq!(
            resolve(0, "cakewallet"),
            "http://xmr-node.cakewallet.com:18081"
        );
        assert_eq!(
            resolve(0, "https://example.com:18089"),
            "https://example.com:18089"
        );
        // Explicit scheme URLs must bypass curated substring matching.
        assert_eq!(
            resolve(0, "https://seth.custom.invalid:18089"),
            "https://seth.custom.invalid:18089"
        );
        assert_eq!(
            resolve(0, "http://node.sethforprivacy.com:18089"),
            "http://node.sethforprivacy.com:18089"
        );
        assert_eq!(resolve(0, "example.com:18089"), "http://example.com:18089");
        assert_eq!(resolve(0, "example.com"), "http://example.com:18081");
    }
}
