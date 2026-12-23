# What xmrtui is missing

A gap analysis against **monero-wallet-cli 0.18.5.x** and **Cake Wallet
(Monero.com)**, and a plan for closing the gaps that make sense in a
terminal.

Basis: the CLI command set shipped with Monero 0.18.5, and Cake Wallet's
documented features as of November 2026 (coin control, address book,
accounts, built-in Tor, swap integrations, encrypted backup). Where the
two disagree, the entry says which one has it.

The current feature set is in [`wallet.md`](wallet.md); this file is only
the delta. Last updated: December 2026 — shipped entries are struck
through and marked `—`.

## How to read the tables

- **CLI** — `monero-wallet-cli` has it.
- **Cake** — Cake Wallet has it.
- **xmrtui** — what this app does today.
- **TUI fit** — `good` (the terminal is a fine home for it), `awkward`
  (doable, worse than a GUI), `no` (the medium makes it meaningless).
- **Pri** — `P0` next, `P1` soon, `P2` later, `won't` deliberately out.

Effort is `S` (up to half a day), `M` (one to two days), `L` (three days
or more, usually because core changes are involved).

## 1. Wallet and keys

| Feature | CLI | Cake | xmrtui | TUI fit | Pri |
| --- | --- | --- | --- | --- | --- |
| Create / restore from seed | yes | yes | yes | good | — |
| Restore from spend+view hex | yes | no | yes | good | — |
| Seed passphrase (offset) | yes | yes | behind `seed-passphrase` | good | — |
| 13 mnemonic languages on restore | yes | yes | yes | good | — |
| Choose seed language on create | yes | yes | yes (uses the active UI language) | good | — |
| Show seed again after creation | yes (`seed`) | yes (with password) | yes (`/seed`, with password) | good | — |
| Change wallet password | yes (`password`) | yes | yes (`/password`) | good | — |
| Multiple wallets, list/switch/delete | yes | yes | yes (list, `/rm`, `/rename`) | good | — |
| Encrypted backup file export/import | no | yes | yes (`/backup`, the wallet file *is* it) | good | — |
| Watch-only (view key) wallet | yes | no | yes (`viewonly:` restore, sends refused) | good | — |
| Export spend/view key | yes | no | yes (`/keys` card) | good | — |
| Offline / cold signing (sign, submit) | yes | no | **no** | awkward | P2 |
| Multisig | yes | no | **no** | awkward | won't (for now) |
| Hardware wallet | yes | yes | **no** | no | won't |
| Accounts (create, switch, label) | yes | yes | yes (`/account` picker) | good | — |
| Subaddress labels/names | yes (`label`) | yes | yes (`/name`) | good | — |
| Auto-lock | no | yes | yes | good | — |

Notes:

- ~~**Password change**~~ — shipped: `/password` asks for the current
  and new passwords, decrypts the file first, then re-encrypts with the
  same save path; the core test reopens with the new password.
- ~~**Show the seed again**~~ — shipped: `/seed` asks for the file
  password, then prints the 25 words. The file holds scalars, so the
  words are re-encoded from the spend key; that always restores the
  wallet without a passphrase, and for a wallet created with an offset
  it is not the phrase written down at creation. No file-format change.
- ~~**Multiple wallets**~~ — shipped: the lock screen is the shelf
  (`list_wallets()`, ↑↓ + enter unlocks the highlighted file), `/open`
  still works, and `/rm <name>` and `/rename <old> <new>` (both ask for the
  source file password) manage the files while no wallet is open.
- ~~**Watch-only**~~ — shipped: restore accepts `viewonly:<view key
  hex>`, the wallet has no spend key (`Keys::is_view_only()`), and send
  and sweep refuse with `watch-only wallet — cannot spend`. Scanning,
  address, balance and history work as usual.
- ~~**Seed language on create**~~ — shipped: a new wallet's 25 words are
  generated in the active UI language (`/lang`); all 13 mnemonic
  languages still restore.
- ~~**Accounts**~~ — shipped: `/account` opens a picker that switches,
  creates and labels accounts.
- ~~**Keys card**~~ — shipped: `/keys` shows the view and spend keys
  (spend reads `none (watch-only)` on a watch-only wallet); `v`/`s` copy
  them with a 30 s clear, and the values never go to `/debug`.
- ~~**Encrypted backup file**~~ — shipped: `/backup [path]`, and `b` on
  the keys card, save the wallet and copy the encrypted file itself
  (`0600`, never overwriting) to `~/.xmrtui/exports/` or the given path.
  Keys, history and labels are all inside it, so there is no plaintext
  key export and no second format to keep in sync. Restoring is copying
  the file back into `~/.xmrtui/wallets/` and `/open`.
- **Multisig** is possible in a TUI in the same way it is possible in the
  CLI (files and hex exchanged out of band), but it is a large surface
  with no GUI counterpart to learn from. Not before the smaller gaps.

## 2. Sending and coin control

| Feature | CLI | Cake | xmrtui | TUI fit | Pri |
| --- | --- | --- | --- | --- | --- |
| Single send with review | yes | yes | yes | good | — |
| Batch send (one tx, many payees) | `transfer_split` | partial | yes (`/send +`) | good | — |
| Send all / sweep | yes | yes | yes (`/sweep`) | good | — |
| Sweep dust below a size | yes | no | yes | good | — |
| ~~Sweep one output by txid~~ | yes | no | yes (`/sweep … tx <txid>`) | good | — |
| Choose fee priority | yes | yes | yes (4 levels) | good | — |
| Custom fee (multiplier / absolute) | partial | yes | **no** | good | P2 |
| Freeze / thaw outputs | yes | yes | yes (`/outputs`, `f`) | good | — |
| Pick which outputs fund a send | `unspent_outputs`+manual | yes (coin control) | yes (`/outputs`, `s`) | good | — |
| Label an output | no | yes | yes (`/outputs`, `r`) | good | — |
| ~~Send from a chosen subaddress~~ | yes | no | yes (`/send … from <source>`, form `from`) | good | — |
| Locked transfer (`unlock` height) | yes | no | **no** | awkward | P2 |
| Payment ID / integrated address | yes | no | **no** | good | P2 |
| OpenAlias recipient | yes | yes | yes (DoH lookup before parsing) | good | — |
| Amount typed in fiat | no | yes | yes (`$50`, `50 USD`, `10 us`; also in `/swap`, `/request`, `/donate`) | good | — |
| Dust-change guard (`ignore-fractional-outputs`) | yes | no | **no** | good | P2 |
| ~~Address book / contacts~~ | yes | yes | yes (`/contact`, `^O`) | good | — |
| Open a tx in an explorer | no | no | yes (`o`) | good | — |

Notes:

- ~~**Coin control**~~ — shipped: frozen key images live in an
  append-only section 15 of the wallet file (a rescan renumbers outputs,
  a key image is stable), `signable_for`/`draft_send` take an optional
  picked set that is used exactly as chosen, frozen outputs are skipped
  by automatic selection and by sweeps, and `/outputs` lists every
  unspent coin with `f` to freeze/thaw and `s` to pick. Picks are
  session state, freezes are saved.
- ~~**Send from a chosen subaddress**~~ — shipped: `wallet::SendSource`
  (`Aggregate` default, or `Address(account, minor)`) restricts input
  selection and picked outputs to that address and returns change there.
  `/send … from <source>`, `/sweep … from <source>`, the send form's
  `from` field and MCP `send`'s optional `from` share the syntax `main`,
  `N`, or `account/minor`; `SendSource::parse` and
  `validate_send_source` guard the parsed source at the edges and against
  the scanned range.
- ~~**Sweep one output by txid**~~ — shipped: `/sweep <address> tx <txid>`
  (and `from <source>`) selects only unspent, unlocked, unfrozen outputs
  created by that transaction via `sweep_tx_candidates_from` /
  `draft_sweep_tx_from`.
- ~~**Output labels**~~ — shipped: append-only section 16 holds
  `key image -> name`, `r` on `/outputs` edits the highlighted coin in
  place (empty clears), and the pane has a `name` column. Keyed by key
  image for the same reason a freeze is: a rescan renumbers the outputs,
  not the coin. It is decoration only — nothing about spending reads it.
- **Subaddress labels** (shipped) are one more append-only map
  `(account, minor) -> String`, a `/name <text>` command, and
  `sub_label_named` keeping the index in front of the name
  (`sub 3 rent`). Everything that already calls `wallet::sub_label`
  needed only the name handed to it.
- ~~**Address book**~~ — shipped: `~/.xmrtui/contacts` holds one
  `<network>\t<name>\t<address>` row per contact (`0600`), `/contact
  add|rm|list` manages it, and `^O` on the send and receive panes opens
  the picker (Enter fills the send destination and copies the address).
- ~~**OpenAlias**~~ — shipped: `core/openalias.rs` resolves `oa1:xmr`
  TXT records over DNS-over-HTTPS through the Tor-aware proxy, checks
  the DNSSEC `AD` flag, and runs before address parsing in the send form
  and sweep. A spinner covers the lookup; the resolved address is shown
  for confirmation, never sent to the name directly.
- **Fiat amounts** must use the *current* quote and the review must show
  both numbers; a rate that moved between typing and signing is a
  disagreement the user has to see. Shipped that way: conversion happens
  at submit and at review from the live quote, and both numbers print.
  The same conversion applies in `/swap` when selling XMR (`10usd`); a
  fiat amount for any other sell coin is refused, naming the reason.

## 3. Receiving and activity

| Feature | CLI | Cake | xmrtui | TUI fit | Pri |
| --- | --- | --- | --- | --- | --- |
| Main address + subaddresses | yes | yes | yes | good | — |
| New subaddress per payer | yes | yes | yes (`n`) | good | — |
| Walk/select existing addresses | yes | yes | yes | good | — |
| QR code render | no | yes | yes | good | — |
| QR code scan | no | yes | **no** | no | won't |
| Receive with an amount baked in | `integrated_address` only | yes (request/invoice) | yes (`a`, `monero:…?tx_amount=`) | good | — |
| Subaddress labels | yes | yes | yes (`/name`) | good | — |
| Per-address balance ("holdings") | no | yes | yes | good | — |
| ~~Address book / contacts~~ | yes | yes | yes (`/contact`, `^O`) | good | — |
| Transaction notes | yes | yes | yes (`/note`) | good | — |
| Pending (mempool) outgoing txs | yes | yes | yes (height 0, scan confirms) | good | — |
| Filter/sort history | partial | yes | yes | good | — |
| CSV export | no | no | yes | good | — |
| Donation address / donate command | yes | yes | yes (`/donate`, `/tip`) | good | — |
| Incoming-payment notification | no | yes | yes (flash + sound + OSC 777) | good | — |
| Hide balances / privacy screen | no | yes | yes (`s`, `/stealth`) | good | — |

Notes:

- ~~**Receive-with-amount**~~ — shipped: `a` on the receive pane (or
  `/request [xmr]`) opens a card with the amount, the address and a live
  QR preview; Enter sets a `request` row and switches the pane's QR to
  the `monero:<address>?tx_amount=<xmr>` link other wallets scan, which
  `c` copies. An empty amount clears it, and it is never saved — the
  amount belongs to the invitation, not the wallet.
- ~~**Pending sends**~~ — shipped: a send is recorded at height 0 when
  it is broadcast, the activity row says `pending` instead of a date, the
  detail view states that it is waiting for a block, and a scanned block
  whose transaction hash matches fills in the real height and time. A
  dropped transaction stays pending instead of ageing into a confirmation
  it never had; the hex is still on the row for a rebroadcast.
- **Payment ID** is deliberately `P2`: 64-bit payment IDs still work in
  integrated addresses, but they are a legacy identifier and a TUI that
  already hands out a fresh subaddress per payer has the better tool.

## 4. Network, privacy, nodes

| Feature | CLI | Cake | xmrtui | TUI fit | Pri |
| --- | --- | --- | --- | --- | --- |
| Remote daemon | yes | yes | yes | good | — |
| Curated node list | no | yes | yes (18, hardcoded) | good | — |
| Custom node URL | yes | yes | yes | good | — |
| Persist the chosen node | yes | yes | yes (`~/.xmrtui/node`) | good | — |
| Node auth (user:pass / cookie) | yes | yes | yes (`user:pass@` URL, `~/.xmrtui/node-auth`) | good | — |
| Node latency/height before commit | no | yes | yes (`r` re-test) | good | — |
| Automatic node failover | no | partial | yes (`/set failover on\|off`) | good | — |
| Tor / SOCKS5 proxy | yes (`set proxy`) | yes | yes (`/set tor`) | good | — |
| `.onion` nodes | no (needs Tor) | yes | yes (4 mainnet + typed) | good | — |
| Local node | no | no | yes (`--local-node`, `/local`) | good | — |
| Solo mining to your own wallet | no | no | yes (`/miner`) | good | — |
| Node settings in the TUI | no | no | yes (`o` on `/local`, every key in `cuprate.toml`) | good | — |
| Node log / live steps | no | no | yes (`/local`) | good | — |
| Multiple networks | yes | yes | yes | good | — |
| OpenAlias | yes | yes | yes (send form; see §2) | good | — |

Notes:

- ~~**Persisting the node**~~ — shipped: one `~/.xmrtui/node` file of
  `<network> <url>` rows, written when a connect succeeds and loaded at
  unlock before the first scan. A failing saved node is reported, not
  replaced by a public one.
- ~~**Automatic node failover**~~ — shipped: a node that stops answering
  the 30s tip check is replaced once per outage by another curated node on
  the same network, ranked from the last probe (`r`), at most three tried
  (5s clearnet, 30s onion), `.onion` skipped while Tor is off and local
  addresses neither left nor chosen. The switch is announced and saved to
  `~/.xmrtui/node`; `/set failover off` reports a dead node instead. A
  saved node that is down at unlock is still reported rather than swapped.
- ~~**Tor**~~ — shipped: `/set tor off|on|only` in `~/.xmrtui/tor`.
  The hyper-based daemon transport cannot speak SOCKS, so an onion daemon
  is reached through a loopback bridge that tunnels each connection
  through the SOCKS5 proxy (`XMRTUI_TOR_SOCKS`, default `127.0.0.1:9050`);
  the REST helpers that build their own URLs route through the same
  bridge, and price/CypherGoat use reqwest's SOCKS support. `only`
  refuses clearnet (loopback exempt), so an outage fails closed. Four
  mainnet onion operators were checked through Tor before being added
  (`stormycloud-tor`, `unredacted-tor`, `monero.one-us`, `monero.one-eu`);
  the Node pane marks them and shows the mode, SOCKS endpoint and, for a
  Tor this app started, its bootstrap percentage. Turning the mode on —
  or launching with it saved on — also starts a local Tor when the SOCKS
  port is silent: the system service first, then an unprivileged `tor`
  under `~/.local/share/xmrtui/tor`; a proxy already listening is left
  alone. The pid of that spawned `tor` is kept in `~/.xmrtui/tor.pid`, so
  `/tor off` stops it and only it.
- **Local node** — the child is independent of the wallet connection: a
  lock, an unlock, or a `/connect` to a remote leaves it syncing. Only `x`
  on `/local`, a `/network` switch to another chain, or quitting the TUI
  stops it, and the chain on disk makes the next start continue from the
  last block instead of bootstrapping again. The pane reads `get_info` for
  height, target, chain size, tx pool and version, derives a sync rate,
  and calls it stalled only when the measured rate is zero; peers show as
  unknown because cuprated still returns placeholder connection counters
  (a zero it did not measure must not read as "no peers"); it also
  tails the child's log for the steps that are only ever text. `s` on
  `/local` (or `/service install`) runs the same child under a background
  user service (systemd on Linux, `launchd` on macOS, Task Scheduler on
  Windows; same binary, config, data directory and RPC port; enabled
  and started, and outliving the TUI), the pane's `service` row shows the
  live service state, `/service status` asks it directly, `/service
  remove` stops and deletes the unit but keeps the chain, and a later
  local start dials a running service instead of starting a second node.
  A running unit is reported like a child — the same `get_info` numbers
  and the steps from cuprated's tracing files, since the unit's stdout is
  in the journal — and only `x` (a child's key) is refused for it. `o` edits any key in
  `cuprate.toml` in place, comments intact, and applies on the next start. Logs are bounded at launch (8 MiB rotated child log, 256 MiB
  cuprated log directory). The daemon transport is the released
  `monero-simple-request-rpc` 0.1.0 with vendored changes, because
  cuprated rejects JSON-RPC batch probes (400) and requests without
  `Content-Type: application/json` (415) — the stock client reported
  both as an invalid node — and its `new_with_auth` adds Digest/Basic
  node logins. A full mainnet sync and a wallet backfill through it
  were verified end to end; sending and ring lookups through cuprated are
  not yet exercised.
- **Solo mining** — `/miner` search against the connected daemon pays
  the primary address and defaults to every core but two. cuprated's
  `get_block_template` is an upstream `todo!()` (a bare HTTP 500), so
  there xmrtui builds the template locally from `get_miner_data` plus
  one header lookup and submits via `submit_block`; template refusals
  surface the HTTP status and body in the pane. Details in
  [`wallet.md`](wallet.md).
- ~~**Node auth**~~ — shipped: `/connect http://user:pass@host:18081`
  (also accepted in `XMRTUI_DAEMON`; `XMRTUI_DAEMON_LOGIN` for the MCP
  side). The login is stripped from the URL before display, toasts,
  `/debug` and `~/.xmrtui/node`, and kept per `host:port` in
  `~/.xmrtui/node-auth` (0600). Digest (`monerod --rpc-login`) and Basic
  (reverse proxy) challenges are answered by the vendored transport
  (`new_with_auth`) and the plain REST helpers alike; an `.onion` lookup
  happens before `tor::dial` so the loopback bridge keeps the login. A
  401 on connect is reported with the hint rather than as a dead node.
  In the Node pane, `a` opens an Add node card with separate host/URL,
  username and password fields; the login is optional, and an empty
  username keeps the URL's own login or the environment fallback.
- ~~**Node health**~~ — shipped: `r` in the Node pane probes every
  curated node concurrently through the same Tor routing a connect uses,
  and a `probe` column holds each answer's latency and height (or the
  failure). Results are keyed by URL. `/connect`'s own dial time is not
  kept as a separate figure — the probe is the measurement.

## 5. Proofs, auditing, interoperability

| Feature | CLI | Cake | xmrtui | TUI fit | Pri |
| --- | --- | --- | --- | --- | --- |
| Tx key (`get_tx_key` / `check_tx_key`) | yes | no | yes (`p`, `/check`) | good | — |
| Tx proof (`get_tx_proof` / `check_tx_proof`) | yes | no | **won't** (`monero-wallet` has no API) | good | — |
| Reserve proof | yes | no | **won't** (`monero-wallet` has no API) | good | — |
| Message sign / verify | yes | no | **no** | good | P2 |
| Export / import key images | yes | no | ~~**no**~~ yes (`/key-images`) | good | — |
| Export / import outputs | yes | no | **no** | awkward | won't |
| `query_key` (show view key) | yes | no | yes (`/keys`) | good | — |
| Raw signed tx hex | no | no | yes (`c`) | good | — |
| Ring members of a tx | yes (`print_ring`) | no | **no** | awkward | P2 |
| Local cache of ring data (`save_known_rings`) | yes | no | **no** | no | won't |

Notes: tx keys are the one proof feature a normal person needs ("I paid
you, here is the proof"). The key is stored with the history entry at
build time (append-only section 17, after labels, freezes and coin
names); `p` copies `<txid> <tx key> <address>` and `/check` verifies the
triple against the chain, decrypting and commitment-checking the outputs
that belong to the address. Transaction proofs and reserve proofs are a
documented `won't`: `monero-wallet` exposes no API, and reimplementing
the cryptosystem for a second proof format is not worth the audit.
~~**Key images**~~ — shipped as `/key-images export [path]` and
`/key-images import <path>`: the spending wallet seals its outputs'
key images in an xmrtui-specific file under its view key (ChaCha20-Poly1305,
mode `0600`, never overwriting), and a watch-only wallet on a second
machine imports it, asks the daemon which images are spent and fills in
the real per-output key image, spent flags, freezes and coin names. The
import matches by `(txid, output index)` rather than list position, so
scan order and watch-only placeholder images do not matter, and the
wallet file format gains no new section — the existing per-output field
already holds the image. It is not monero-wallet-cli's binary format.

## 6. Swaps and money movement

| Feature | CLI | Cake | xmrtui | TUI fit | Pri |
| --- | --- | --- | --- | --- | --- |
| Non-custodial swap | no | yes | yes (CypherGoat, GhostSwap) | good | — |
| Several providers compared | no | yes | yes (aggregated quote) | good | — |
| Swap status tracking | no | yes | yes (in-session) | good | — |
| Swap history / resume an order | no | yes | partial — newest order resumes, `swap_status` lists saved orders; no TUI history list | good | P2 |
| Buy with card/bank | no | yes | **no** | no (needs KYC web flow) | won't |
| Sell to bank | no | yes | **no** | no | won't |
| Recurring payment templates | no | yes | **no** | good | P2 |
| Fiat price chart | no | yes | **no** | awkward (braille plot) | P2 |

Notes: ~~**saving swap orders**~~ — shipped: created orders are saved
to `~/.xmrtui/swaps` with `0600` permissions, at most 20 rows, newest
first. Only metadata is stored: rail, order id, status, ticker pair,
amounts and creation time — no deposit or payout address. The newest
unfinished order resumes on launch and refreshes from its rail (addresses
are read back from the service). `/set swap-save off` deletes the file
and stops saving; `/set swap-save on` turns it back on. The MCP server
reads the same list with `swap_status` or checks one order live by id.
A TUI screen for browsing old swaps is still missing.
Buy/sell is deliberately out: it requires identity documents and a
browser, and a TUI that pretends otherwise is a link with extra steps.

## 7. Agent interface (MCP)

| Feature | xmrtui today | Pri |
| --- | --- | --- |
| Balance (bounded sync) | `get_balance` | — |
| Swap quote / create | `quote_swap`, `create_swap` | — |
| Send | `send` (optional `from` source address) | — |
| Address / subaddress, new subaddress | `get_address`, `list_addresses`, `new_subaddress` | — |
| Transaction list with notes | `list_transactions` | — |
| Swap status | `swap_status` — saved orders, or live by order id | — |
| Spend limits / confirmation gate | **shipped** — `XMRTUI_MAX_SEND` / `XMRTUI_DAILY_CAP`, checked in core | P1 |
| Key export / proofs | **shipped** — `get_keys`, `get_tx_key`, `check_tx_key` (behind `XMRTUI_MCP_READS=1`) | — |

Notes: the read-only tools are cheap and make the server useful for
reporting, not just spending. The spend gate is the security item: a
per-call cap and a rolling daily cap from the environment
(`XMRTUI_MAX_SEND`, `XMRTUI_DAILY_CAP`) checked in core next to
`check_payments`, so the TUI inherits the same policy if it is ever
wanted there. "No confirmation step" is defensible only with a cap.
Shipped as designed: only broadcast sends count toward the daily
total (history is the ledger, deduped by tx hash), a cap of 0 refuses
everything, a misconfigured value refuses every spend rather than
uncapping silently, and the caps are reported under `caps` in
`get_balance`/`get_address`. The TUI does not read them — a human
reviewing the confirm screen needs no cap. Key export and proofs shipped
as `get_keys` (address, view and spend key; `spend_key` is null on a
watch-only wallet), `get_tx_key` (a send this wallet built, with its
history row when present) and `check_tx_key` (verify a `<txid> <tx key>
<address>` triple against the chain without the sender's wallet). All
three are wallet read tools and refuse until `XMRTUI_MCP_READS=1`;
`get_keys` is the most sensitive of the set and the server instructions
say to call it only when the owner asked for a key export.

## 8. Interface and comfort

| Feature | CLI | Cake | xmrtui | TUI fit | Pri |
| --- | --- | --- | --- | --- | --- |
| Mouse | no | yes | yes | good | — |
| 20 colour palettes | no | themes | yes | good | — |
| Fiat display on balance | no | yes | yes | good | — |
| Fiat per transaction | no | yes | yes (block-time rate) | good | — |
| Hidden balances | no | yes | yes (`s`, `/stealth`, session only) | good | — |
| History charts / sparkline | no | yes | **no** | awkward | P2 |
| UI translations | no | yes | yes (8 languages, English fallback) | good | — |
| Desktop notification on payment | no | yes | yes (OSC 777, with the sound) | good | — |
| Multiple wallets in one window | no | yes (tabs) | **no** | good | P2 |

Notes: hidden balances (`/set hide on`) is ten lines and belongs with
the auto-lock work — a locked screen already hides everything; a
shoulder-surfing screen does not. ~~**Per-transaction fiat**~~ —
shipped: one CoinGecko range request covers the wallet's history, each
row is priced at the rate nearest its block time, and the detail view
shows the same figure. A row with no price stays blank, never zero.
The fiat column sorts by that worth, not by XMR amount.

## Plan

Ordered so each milestone is shippable on its own and later ones do not
have to undo earlier file-format decisions.

### M0 — Paper cuts (one release, mostly `S`)

1. ~~**Persist the node**~~ — shipped: `~/.xmrtui/node` holds one
   `<network> <url>` row per network, written only after a connect
   answers, and an unlock dials the row for its network before the first
   scan. Typed URL, then this session's node, then the saved one.
2. ~~**Change password**~~ — shipped: `/password` asks for current + new
   twice, decrypts the file with the current one first, then re-encrypts
   via the existing save path. The core test reopens the file with the
   new password and fails with the old.
3. ~~**Subaddress labels**~~ — shipped: append-only section 14
   `(account, minor) -> String`, `/name [text]` (bare clears), and
   `sub_label_named` rendering `sub 3 rent` in activity, holdings and the
   receive header. Tests: a name survives a reopen, a bare `/name`
   removes it, and an unlabelled address still renders as `sub 3`.
4. ~~**Wallet list on the welcome screen**~~ — shipped: the lock card
   lists the files with ↑↓ and enter opening the highlighted one, `/open`
   stays for typing a name, and `/rm`/`/rename` work while locked. Both
   open a card and only act after the file password is entered.
5. ~~**Pending sends visible**~~ — shipped: a broadcast send is stored at
   height 0, renders as `pending`, and is completed by the scan that finds
   its hash in a block. A row that is never mined keeps saying pending.

### M1 — Privacy and control (`M`/`L`, one or two releases)

1. ~~**Tor / SOCKS5**~~ — shipped: `core/tor.rs` holds the SOCKS5
   dial, the loopback bridge used by the daemon transport (and its REST
   helpers) and the reqwest proxy used by price and swaps;
   `/set tor on|off|only` persists in `~/.xmrtui/tor`, `only` fails
   closed. Tests use a local SOCKS listener that records destinations.
   Verified against public onion daemons over a real Tor, and four of
   them are now curated mainnet rows; the Node pane shows the mode in
   force, the SOCKS endpoint, bootstrap progress and `via tor` on an
   onion connection. `/tor on` (and a launch with the mode saved) starts a
   local Tor when none answers; `/tor off` stops a proxy this app started
   and leaves a system one alone.
2. ~~**Coin control**~~ — shipped: freeze flags keyed by key image
   (append-only section 15); `/outputs` pane listing amount, height,
   address, frozen and picked; `f` freezes, `s` selects; `draft_send`
   takes an optional picked set; frozen outputs are excluded from
   automatic selection and from sweeps, with a message that names the
   freeze instead of claiming no coins. Tests: a freeze survives a
   reopen, a picked set must be the wallet's own, and a frozen output is
   never a sweep candidate.
3. ~~**Address book**~~ — shipped: `~/.xmrtui/contacts` (`0600`, network
   + name + address), `/contact add|rm|list`, and the `^O` picker on the
   send and receive screens. Validation happens at add time; blank,
   duplicated and wrong-network entries are refused there.
4. ~~**OpenAlias**~~ — shipped: DNS-over-HTTPS TXT lookup with a DNSSEC
   check before address parsing in the send form and sweep; the resolved
   address is shown for confirmation, never sent to the name directly.
5. ~~**Node health**~~ — shipped: `r` re-tests the curated list and the
   Node pane's `probe` column shows latency and height per row.

### M2 — Accounts and receiving (`M`/`L`)

1. ~~**Accounts**~~ — shipped: `/account` opens a picker that switches,
   creates and labels accounts; the active account's address and balance
   are what the panes show.
2. ~~**Receive-with-amount**~~ — shipped: `a` / `/request <xmr>` sets
   the amount, the QR payload becomes
   `monero:<addr>?tx_amount=…`, and `c` copies the full URI.
3. ~~**Fiat amount entry**~~ — shipped: `$50` (or `50 USD`) in the amount
   field converts at the displayed quote, the field previews the XMR,
   and the review shows both numbers. No quote loaded refuses with the
   reason named; a foreign symbol is refused, never guessed.

### M3 — Proofs and auditing (`M`)

1. **Tx key at build time** — append-only section 17; show it in the
   transaction detail; `p` copies `<txid> <txkey> <address>` for a
   recipient to check. **Shipped.**
2. **Check a tx key** — paste the triple, report confirmed/amount.
   **Shipped as `/check`, including local re-derivation of the
   outputs and the chain commitment check.**
3. **Tx proof / reserve proof** — `won't`: `monero-wallet` exposes no
   API, and a second proof cryptosystem is not worth a half-proof.
4. ~~**Key images export/import**~~ — shipped: `/key-images export
   [path]` and `/key-images import <path>` for watch-only accounting
   from a second machine, encrypted under the view key; no new file
   section.

### M4 — Agent parity and safety (`M`)

1. ~~**Read tools**~~ — shipped: `get_address`, `list_addresses`,
   `new_subaddress`, `list_transactions`.
2. ~~**Spend policy**~~ — shipped: `XMRTUI_MAX_SEND`, `XMRTUI_DAILY_CAP`,
   checked in core; refusals name the cap. A cap of 0 refuses everything;
   the daily total counts only broadcast sends.
3. ~~**Swap status tool**~~ — shipped: persisted orders in
   `~/.xmrtui/swaps` (opt-out `/set swap-save off`) and `swap_status` in
   MCP, listing saved orders or checking one order live by id.
4. ~~**Key export / proofs**~~ — shipped: `get_keys`, `get_tx_key` and
   `check_tx_key` behind `XMRTUI_MCP_READS=1`.

### M5 — Long tail (optional, each `M`/`L`)

Offline signing, custom fees, payment IDs, locked transfers, TUI swap
history list, price chart, recurring templates.

## What we will not build

- **Hardware wallets** — USB HID plus a device protocol, in a program
  whose whole interface is a keyboard. Cake exists for this.
- **Multisig** — possible, but a large, dangerous surface with few TUI
  users. Revisit only if asked.
- **Buy/sell with fiat** — KYC web flows; a link is the honest version.
- **Camera QR scanning** — there is no camera. Paste, OSC52, or a file.
- **Biometrics / PIN / Cake 2FA** — a terminal has no secure enclave; the
  file password and auto-lock are the equivalents.
- **Resident spending-wallet daemon** — the TUI process owns the spending
  wallet and its lock; a client/server wallet daemon is a different product.
  For background payment alerts while closed, `xmrtui --watch-sync` and
  `/watch enable` run a one-shot timer (systemd on Linux, `launchd` on macOS,
  Task Scheduler on Windows) against a **watch-only** wallet (refusing
  spending wallets) and raise desktop notifications via `notify-send`,
  `osascript`, or Windows Toast.
- **Cloud backup** — an encrypted file the user copies is better than an
  account that can be locked.
- **Full UI translation coverage** — new strings may ship in English
  with the existing fallback; seed languages stay supported because
  they are data, not UI.
- **A wallet RPC server** — `monero-wallet-rpc` already exists and the
  MCP server covers the agent case.
- **Multi-coin** — this is a Monero wallet.

## Sequencing at a glance

| Milestone | Theme | Size | Blocked by |
| --- | --- | --- | --- |
| M0 | paper cuts — all shipped | S–M | — |
| M1 | Tor, coin control, OpenAlias ✓, node health ✓ | M–L | — |
| M2 | accounts ✓, receive-with-amount ✓, fiat entry ✓ | M–L | — |
| M3 | tx keys ✓, key images ✓; tx/reserve proofs `won't` | M | — |
| M4 | read tools ✓, spend caps ✓, swap status ✓, key export/proofs ✓ | M | — |
| M5 | long tail, picked by demand | — | — |

Section 14 is taken (subaddress names). The file-format decisions worth
making early, because they are append-only additions that are painful
to retrofit, are all shipped: **section 15 — frozen key images**,
**section 16 — coin names** and **section 17 — tx keys**. Everything
else above is UI or transport.
