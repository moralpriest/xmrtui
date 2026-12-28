# Security Policy

`xmrtui` is a non-custodial Monero wallet. Your spend keys, view keys, and
mnemonic seeds never leave your machine.

## Cryptographic & Memory Hygiene
- **Encrypted at rest (`XMRWAL02`):** Wallet files (`.xmrw`) are encrypted with
  ChaCha20-Poly1305 using an Argon2id-derived key (64 MiB, 3 passes, 1 lane,
  parameters stored in the header and authenticated as AEAD Associated Data)
  and written atomically with `0600` permissions.
- **Process & memory hardening:** Core dumps are disabled (`RLIMIT_CORE=0`),
  non-root `ptrace` attachment is disabled (`PR_SET_DUMPABLE=0` on
  Linux/Android, `PT_DENY_ATTACH` on macOS release builds), derived keys are
  best-effort locked into physical RAM (`mlock`/`VirtualLock`), and spend/view
  scalars, wallet passwords, per-transaction proof keys (`tx_keys`), serialized
  plaintext buffers, and TUI unlock/seed input fields are zeroized in memory
  via `zeroize` on clear and on `Drop`.
- **Clipboard hygiene:** Copying a 25-word mnemonic seed via OSC52 schedules an
  automatic 30-second clipboard clear.
- **Node & RPC isolation:** The embedded Cuprate node (opt-in via
  `--local-node`, `/local`, or `/service`, spawned internally with
  `--xmrtui-cuprate-node`) enforces loopback-only unrestricted RPC binding
  (`127.0.0.1` / `::1`) both in `/local` setting edits (including inline TOML
  tables) and at launch inside `run_child` and `launch`.
- **Node credentials:** A daemon login (`user:pass@` in the URL or
  `XMRTUI_DAEMON_LOGIN`) is stripped from the URL before it is displayed,
  logged, written to `~/.xmrtui/node`, or embedded in `/watch` OS units, and
  is zeroized in memory. It is stored only in `~/.xmrtui/node-auth` (mode
  `0600`). That file is plain text because Digest auth needs the original
  password to answer each challenge, so treat it like a saved password.
- **Tor routing:** Built-in Tor support (`/tor` and `/set tor`, persisted in
  `~/.xmrtui/tor`; there is no `--tor` CLI flag) routes `.onion` daemons,
  price feeds, swaps (dynamically across runtime mode switches), and Stratum
  pool mining over SOCKS5h. In `only` mode, non-loopback clearnet daemons,
  clearnet failover candidates, explorer launches, and unproxied embedded
  Cuprate clearnet P2P fail closed.

## Transparency & Fees
- **Swaps (`/swap`) & Relay:** Default CypherGoat swap quotes and order
  creation route through the project's stateless, zero-log relay
  (`https://swap.cypher-punks.com`, also available over Tor) so released
  binaries do not embed API keys. Set `XMRTUI_RELAY=direct` with your own
  `CYPHERGOAT_API_KEY` to bypass the relay, or use the GhostSwap rail directly.
  Affiliate referrals fund `xmrtui` development at no extra markup above the
  quoted rate. In addition, **XMR-funded swaps** (XMR → other assets) add a
  transparent **2% dev fee** on top of the swap deposit amount, sent as a
  second output in the same transaction to `836BwJVgtqrPQ5d78vc3aRGoPR3pgashrL5H9AeX6r64gTtQSQprjKrZ2zzkQX49JWCnJMCrMK2zoHpryS472TgGNShet21`
  and displayed on both the quote and Send Review screens.
- **Remote nodes:** Curated clearnet remote nodes use plain HTTP when Tor is
  `off`. For full network privacy, enable Tor (`/tor only`) or run the
  embedded local Cuprate node (`/local` or `/service install`).
- **Miner (`/miner`):** Solo and Stratum pool mining on Mainnet includes a
  transparent **1% dev fee** (1 in every 100 rounds mines to the project's
  donation address). Stagenet and Testnet always mine 100% to your wallet.

## Dependency Audits

The `audit` workflow runs `cargo audit` on both lockfiles on every push and
once a week. `cargo update` keeps the client and relay trees current. Five
advisories cannot be cleared from this repository, because they live in
dependencies of cuprated, monero-oxide or arti and the fix is a breaking
upstream bump. They are listed with their source in
[`.cargo/audit.toml`](.cargo/audit.toml), which the audit reads and skips.
An entry leaves that file when the upstream release lands.

## Reporting a Vulnerability
If you discover a security or cryptographic issue, please open a private
security advisory on GitHub or contact the maintainer directly before public
disclosure.
