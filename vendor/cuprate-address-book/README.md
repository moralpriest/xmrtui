# Cuprate Address Book (vendored copy)

Vendored from [`Cuprate/cuprate`](https://github.com/Cuprate/cuprate) at tag
`cuprated-0.1.0-preview` (`318c2de`, MIT) with one addition:

- **Static IP/CIDR ban list (`src/ban_list.rs`).** Loads a `monerod`-format
  `ban_list.txt` (exact IPv4/IPv6 addresses and CIDR subnets, `#` comments)
  from `CUPRATE_BAN_LIST` or `<peer_store_directory>/ban_list.txt` at startup,
  filtering out banned peers from persisted peer lists, incoming peer lists,
  outbound connections, and inbound connections (`GetBan`).

`[patch."https://github.com/Cuprate/cuprate"]` in the workspace root points
`cuprate-address-book` here. Remove this vendored copy once upstream Cuprate
adds native ban list support.
