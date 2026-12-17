//! Static IP/CIDR ban list (monerod `ban_list.txt` format).
//!
//! Supports exact IPv4/IPv6 addresses and CIDR subnets (e.g. `45.13.179.0/24`),
//! `#` comments, and blank lines.

use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::{Path, PathBuf},
};

/// Environment variable pointing to a static `ban_list.txt` file.
pub const BAN_LIST_ENV: &str = "CUPRATE_BAN_LIST";

/// Default filename checked inside `peer_store_directory` when [`BAN_LIST_ENV`]
/// is unset.
pub const BAN_LIST_FILENAME: &str = "ban_list.txt";

/// A parsed static ban list of exact IPs and CIDR subnets.
#[derive(Debug, Default, Clone)]
pub struct StaticBanList {
    v4_ips: HashSet<u32>,
    /// Fast O(1) lookup for `/24` IPv4 subnets (stored as `bits >> 8`).
    v4_slash24: HashSet<u32>,
    v4_cidrs: Vec<(u32, u32)>,
    v6_ips: HashSet<u128>,
    v6_cidrs: Vec<(u128, u128)>,
}

impl StaticBanList {
    /// Total number of rules (exact IPs + CIDR subnets).
    pub fn len(&self) -> usize {
        self.v4_ips.len()
            + self.v4_slash24.len()
            + self.v4_cidrs.len()
            + self.v6_ips.len()
            + self.v6_cidrs.len()
    }

    /// Whether the ban list has no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Load a ban list from `CUPRATE_BAN_LIST` if set, otherwise from
    /// `<peer_store_dir>/ban_list.txt` if present.
    pub async fn load_from_env_or_dir(peer_store_dir: &Path) -> Self {
        let path: Option<PathBuf> = std::env::var_os(BAN_LIST_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                let candidate = peer_store_dir.join(BAN_LIST_FILENAME);
                candidate.is_file().then_some(candidate)
            });

        let Some(path) = path else {
            return Self::default();
        };

        match tokio::fs::read_to_string(&path).await {
            Ok(text) => {
                let list = Self::parse(&text);
                tracing::info!(
                    "Loaded {} static ban list entries from {}",
                    list.len(),
                    path.display()
                );
                list
            }
            Err(e) => {
                tracing::warn!("Could not read ban list {}: {e}", path.display());
                Self::default()
            }
        }
    }

    /// Parse a `monerod`-compatible `ban_list.txt` string.
    pub fn parse(text: &str) -> Self {
        let mut list = Self::default();
        for (idx, raw_line) in text.lines().enumerate() {
            let line = raw_line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if !list.insert_entry(line) {
                tracing::warn!(
                    "Ignoring invalid ban list entry on line {}: {:?}",
                    idx + 1,
                    line
                );
            }
        }
        list.v4_cidrs.sort_unstable();
        list.v4_cidrs.dedup();
        list.v6_cidrs.sort_unstable();
        list.v6_cidrs.dedup();
        list
    }

    fn insert_entry(&mut self, entry: &str) -> bool {
        if let Some((ip_str, prefix_str)) = entry.split_once('/') {
            let Ok(prefix) = prefix_str.trim().parse::<u32>() else {
                return false;
            };
            match ip_str.trim().parse::<IpAddr>() {
                Ok(IpAddr::V4(v4)) if prefix <= 32 => {
                    let bits = u32::from(v4);
                    if prefix == 32 {
                        self.v4_ips.insert(bits);
                    } else if prefix == 24 {
                        self.v4_slash24.insert(bits >> 8);
                    } else {
                        let mask = if prefix == 0 {
                            0
                        } else {
                            u32::MAX << (32 - prefix)
                        };
                        self.v4_cidrs.push((bits & mask, mask));
                    }
                    true
                }
                Ok(IpAddr::V6(v6)) if prefix <= 128 => {
                    let bits = u128::from(v6);
                    if prefix == 128 {
                        self.v6_ips.insert(bits);
                    } else {
                        let mask = if prefix == 0 {
                            0
                        } else {
                            u128::MAX << (128 - prefix)
                        };
                        self.v6_cidrs.push((bits & mask, mask));
                    }
                    true
                }
                _ => false,
            }
        } else {
            match entry.parse::<IpAddr>() {
                Ok(IpAddr::V4(v4)) => {
                    self.v4_ips.insert(u32::from(v4));
                    true
                }
                Ok(IpAddr::V6(v6)) => {
                    self.v6_ips.insert(u128::from(v6));
                    true
                }
                Err(_) => false,
            }
        }
    }

    /// Returns `true` if `ip` matches any exact IP or CIDR subnet in the list.
    pub fn contains(&self, ip: IpAddr) -> bool {
        if self.is_empty() {
            return false;
        }
        match ip {
            IpAddr::V4(v4) => self.contains_v4(v4),
            IpAddr::V6(v6) => {
                if let Some(mapped) = v6.to_ipv4_mapped() {
                    if self.contains_v4(mapped) {
                        return true;
                    }
                }
                self.contains_v6(v6)
            }
        }
    }

    fn contains_v4(&self, v4: Ipv4Addr) -> bool {
        let bits = u32::from(v4);
        if self.v4_ips.contains(&bits) || self.v4_slash24.contains(&(bits >> 8)) {
            return true;
        }
        self.v4_cidrs
            .iter()
            .any(|&(net, mask)| (bits & mask) == net)
    }

    fn contains_v6(&self, v6: Ipv6Addr) -> bool {
        let bits = u128::from(v6);
        if self.v6_ips.contains(&bits) {
            return true;
        }
        self.v6_cidrs
            .iter()
            .any(|&(net, mask)| (bits & mask) == net)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_exact_and_cidr_entries() {
        let list = StaticBanList::parse(
            "\
            # Monero Research Lab spy node ban list
            45.13.179.0/24
            5.75.129.208 # inline comment
            2001:db8::/32
            2001:db8:1::1
            not-an-ip
            ",
        );
        assert_eq!(list.len(), 4);
        assert!(list.contains("45.13.179.1".parse().unwrap()));
        assert!(list.contains("45.13.179.254".parse().unwrap()));
        assert!(!list.contains("45.13.180.1".parse().unwrap()));
        assert!(list.contains("5.75.129.208".parse().unwrap()));
        assert!(!list.contains("5.75.129.209".parse().unwrap()));
        assert!(list.contains("::ffff:45.13.179.42".parse().unwrap()));
        assert!(list.contains("2001:db8::1234".parse().unwrap()));
        assert!(list.contains("2001:db8:1::1".parse().unwrap()));
        assert!(!list.contains("2001:db9::1".parse().unwrap()));
    }
}
