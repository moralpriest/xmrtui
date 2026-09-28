//! Curated remote daemons, one per named operator.
//!
//! Feather's clearnet list, trimmed to operators with a reputation.
//! Hardcoded on purpose: a static list can't silently change under the
//! user the way a live crawl (monero.fail) can — and monero.fail itself
//! warns chain-analysis nodes may sit in its dump.
//!
//! No onion/i2p: those need Tor first. No latency probe in v1:
//! connecting *is* the check (`get_info` runs on connect).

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

/// Resolve `/node` input: operator label, hostname fragment, or URL.
/// Bare `host[:port]` gets `http://` (default port :18081).
pub fn resolve(network_idx: usize, s: &str) -> String {
    let q = s.trim().to_lowercase();
    for r in for_network_idx(network_idx) {
        if r.label.contains(&q) || r.host.contains(&q) {
            return r.url();
        }
    }
    if q.contains("://") {
        return s.trim().to_string();
    }
    if q.contains(':') {
        return format!("http://{}", s.trim());
    }
    format!("http://{}:18081", s.trim())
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
    fn resolve_labels_urls_bare() {
        assert_eq!(resolve(0, "seth"), "http://node.sethforprivacy.com:18089");
        assert_eq!(
            resolve(0, "cakewallet"),
            "http://xmr-node.cakewallet.com:18081"
        );
        assert_eq!(
            resolve(0, "https://example.com:18089"),
            "https://example.com:18089"
        );
        assert_eq!(resolve(0, "example.com:18089"), "http://example.com:18089");
        assert_eq!(resolve(0, "example.com"), "http://example.com:18081");
    }
}
