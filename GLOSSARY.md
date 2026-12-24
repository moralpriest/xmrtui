# Glossary

Canonical domain vocabulary for `xmrtui` (see `AGENTS.md` and `docs/agents/domain.md`). Use these terms consistently in code, issues, ADRs, and documentation.

## Wallet and keys

- **Wallet file (`.xmrw`):** Encrypted single-file wallet container (`XMRWAL02`) stored at `~/.xmrtui/wallets/<name>.xmrw`. Holds derived spend/view scalars, outputs, history, notes, subaddress names, frozen coins, and `tx_keys`. Never stores the 25-word mnemonic or password.
- **Watch-only wallet:** A wallet holding only the private view key and public spend key (`Keys::is_view_only() == true`). It can scan balances, generate receive subaddresses, and import key images, and refuses all spend and sweep operations.
- **Seed passphrase (seed offset):** Optional passphrase mixed into the 25-word mnemonic via CryptoNight v0 (`seed-passphrase` Cargo feature) so the same words derive a different spend scalar. Distinct from the wallet file password.
- **Wallet file password:** Password passed to Argon2id to encrypt and decrypt the `.xmrw` file. Never written to disk by the TUI.
- **Key image:** Per-output cryptographic tag derived from the spend key and output key that detects when an output is spent on chain. Exported from a spending wallet in `XMRKI001` format and imported into a watch-only wallet via `/key-images`.
- **Payment proof (`tx_key`):** Per-transaction secret key saved for sends built by this wallet. Combined with `<txid>` and `<address>` in `/check` (or MCP `check_tx_key`) to prove a payment amount against the chain.

## Scanning and balances

- **Fast window (`FAST_WINDOW`):** Two-phase sync strategy that scans the newest `5,000` blocks near the chain tip first so recent funds appear in minutes before older history is backfilled.
- **Backfill gap:** Unscanned block range between `restore_height` and the lower bound of the fast window.
- **Provisional balance (`partial: true`):** Balance reported while a backfill gap remains open. Sends and sweeps are refused until the gap closes because older outputs or spends have not been scanned yet.
- **Unlock window (`UNLOCK_WINDOW`):** Monero's 10-block confirmation maturity window required before a received output moves from locked to unlocked (spendable) balance.
- **Restore index (`~/.xmrtui/restore-index`):** Local plaintext map from wallet fingerprint to earliest receive height so restoring a previously scanned seed skips scanning from block 0.
- **Subaddress lookahead (`SUBADDRESS_LOOKAHEAD`):** Number of minor subaddress indices (`200` per account across `50` accounts) pre-derived during scanning. Handing out an index past the lookahead widens the table and triggers a rescan from `restore_height`.

## Spending and coin control

- **Send source (`SendSource`):** Input selection scope for sends and sweeps: `Aggregate` (whole wallet, change to main) or `Address(account, minor)` (only inputs from that address, change returned to that address).
- **Frozen output:** Unspent output whose key image is recorded in wallet section 15. Excluded from automatic sends and sweeps until thawed in `/outputs`.
- **Picked outputs:** Session-only set of unspent outputs chosen in `/outputs` (`s`). Sends use picked outputs exclusively without adding extra inputs.
- **Coin name:** User-defined label attached to an unspent output by its key image (wallet section 16) so it survives rescans.
- **Sweep:** Spend transaction that consumes all eligible unlocked outputs (entire wallet, one source, dust `below <xmr>`, or one `tx <txid>`) with zero change output.

## Network, privacy, and services

- **Tor mode (`off` / `on` / `only`):** Persisted routing setting in `~/.xmrtui/tor`. `off` disables Tor and refuses `.onion` daemons; `on` enables Tor routing for `.onion` daemons and reqwest traffic; `only` is intended to fail closed against clearnet traffic (see `docs/review-report.md` for open leak fixes).
- **Local node (`/local`):** Embedded `cuprated` Monero node launched as a re-exec'd child process (`--xmrtui-cuprate-node`) owned by the TUI session.
- **User service (`/service`):** Background OS service (Linux systemd user unit, macOS `launchd` agent, Windows Task Scheduler task) running the same embedded `cuprated` binary across TUI exits and logins.
- **Node bootstrap (`/bootstrap`):** Direct peer-to-peer transfer of a synced mainnet local Cuprate chain (`fjall/` and `tapes/`) from one `xmrtui` instance to another over QUIC/UDP, with chunk-verified resume and a compatibility manifest.
- **Bootstrap ticket:** Self-contained cryptographic token (also shown as a QR code) issued by `/bootstrap send` that lets a receiver connect to the sender and verify every transferred chunk.
- **Watch timer (`/watch`):** Background OS timer invoking `xmrtui --watch-sync` against an auto-provisioned watch-only wallet copy (`~/.xmrtui/watch-<net>.xmrw`) to emit desktop payment alerts without exposing spend keys.
- **Failover:** Automatic daemon switch when a mid-session tip check fails on a remote curated node (configurable via `/set failover on|off`).
- **Stealth mode (`s` / `/stealth`):** Session-only UI masking mode that replaces balances, amounts, and addresses with fixed-width bullets (`••••`).

## Swaps and agent interface

- **Swap rail:** Exchange backend selected for `/swap` or MCP swap tools: `cyphergoat` (default, routed via relay or direct API key) or `ghostswap` (partner keypair).
- **Swap relay (`xmrtui-relay`):** Stateless, zero-log HTTP proxy (`https://swap.cypher-punks.com`) that injects the CypherGoat API key and affiliate code server-side so client binaries ship with no embedded secrets.
- **Spend caps (`SpendCaps`):** Owner-configured MCP send limits (`XMRTUI_MAX_SEND` per transaction and `XMRTUI_DAILY_CAP` rolling 24h fee-inclusive limit). With neither set, `xmrtui-mcp` refuses all sends unless `XMRTUI_ALLOW_UNCAPPED_SEND=1`.
- **Headless session (`xmrtui_core::session::Session`):** Non-interactive wallet lifecycle (`open -> connect -> sync -> act`) shared by `xmrtui-mcp` and `xmrtui --watch-sync`.
