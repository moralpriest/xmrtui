<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logo/lockup-horizontal-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="assets/logo/lockup-horizontal-light.svg">
  <img alt="xmrtui" src="assets/logo/lockup-horizontal-dark.svg" width="320">
</picture>

![xmrtui demo](assets/demo.gif)

A Monero wallet for the terminal, plus an MCP server that hands the same
wallet to an AI agent.

Two front ends over one core: `xmrtui` (TUI) and `xmrtui-mcp` (stdio MCP
server). Neither owns any wallet logic — `xmrtui-core` does.

The detailed reference — key derivation and seed passphrases, the exact
wallet file layout, locking, scanning, sends and sweeps, activity notes
and export, swaps, the command and key tables, the MCP tools, and the
security model — is in [`docs/wallet.md`](docs/wallet.md). Security
guarantees and fee disclosures are summarized in [`SECURITY.md`](SECURITY.md).
Architecture, subsystem maps, and storage formats are in [`docs/architecture.md`](docs/architecture.md),
the complete developer and operations reference (env vars, files, CLI flags, commands) is in
[`docs/development.md`](docs/development.md), canonical terms are in [`GLOSSARY.md`](GLOSSARY.md),
the latest full code review is in [`docs/review-report.md`](docs/review-report.md), and
what is still missing beside `monero-wallet-cli` and Cake Wallet is in
[`docs/missing-features.md`](docs/missing-features.md).

## Install

Linux x86_64, macOS arm64 (Apple Silicon), and Android arm64 (Termux), as a release binary, with no toolchain or build:

```bash
curl -fsSL https://raw.githubusercontent.com/moralpriest/xmrtui/main/install.sh | sh
```

[`install.sh`](install.sh) reads the latest release from the GitHub API,
downloads `xmrtui-<tag>-<target>.tar.gz` next to its `sha256`, checks the
digest, and installs `xmrtui` and `xmrtui-mcp` into `~/.local/bin` (or
`$PREFIX/bin` on Termux, which is already on `PATH`). It prints the `PATH`
line when that directory is not already on it. Three environment variables
matter:

| Variable | Meaning |
| --- | --- |
| `XMRTUI_INSTALL_DIR` | install somewhere other than `~/.local/bin` (or `$PREFIX/bin` on Termux) |
| `XMRTUI_VERSION` | a tag (`v0.1.0`), or `latest` (the default) |
| `GITHUB_TOKEN` | optional bearer token; raises the GitHub API rate limit |

The published checksum proves the tarball is the one that release serves; it
does not prove who built it, because the checksum sits beside the archive.
The release job also attests build provenance, which does. With the GitHub
CLI installed, check the file you downloaded:

```bash
gh attestation verify xmrtui-<tag>-x86_64-unknown-linux-gnu.tar.gz \
  --repo moralpriest/xmrtui
```

Actions in `.github/workflows/` are pinned to commits, both lockfiles are
audited against RustSec advisories weekly, and Dependabot keeps the pins and
dependencies current.

Everywhere else, or from a checkout, build the same binary with Cargo:

```bash
cargo install --git https://github.com/moralpriest/xmrtui.git --locked xmrtui-tui
cargo install --git https://github.com/moralpriest/xmrtui.git --locked xmrtui-mcp
```

A release is automated by [`.github/workflows/release.yml`](.github/workflows/release.yml).
On `main`, conventional commits since the last tag pick the next semantic
version, update every Cargo manifest and lockfile, regenerate
[`CHANGELOG.md`](CHANGELOG.md) with matching release notes, tag the commit, and
build Linux x86_64, macOS arm64, Windows x86_64, and Android arm64 binaries.
Other platforms use the `cargo install` lines above.

### Android (Termux)

On an arm64 phone running Termux, the same `install.sh` command downloads the
prebuilt `aarch64-linux-android` release and installs `xmrtui` and `xmrtui-mcp`
into `$PREFIX/bin`:

```bash
curl -fsSL https://raw.githubusercontent.com/moralpriest/xmrtui/main/install.sh | sh
```

To build from source inside Termux instead, install the toolchain and run Cargo:

```bash
pkg install rust clang cmake make
cargo install --git https://github.com/moralpriest/xmrtui.git --locked xmrtui-tui
cargo install --git https://github.com/moralpriest/xmrtui.git --locked xmrtui-mcp
```

Optional Termux packages enable device integration and Tor routing:

- `pkg install termux-api` (with the Termux:API app) for clipboard paste,
  payment notifications, and audio.
- `pkg install tor` (or Orbot on `127.0.0.1:9050`) for `/tor on` and
  `/tor only`.

Then run `xmrtui`. Wallets go to `~/.xmrtui/wallets/`, and the app starts on
the welcome screen even with no wallet and no node yet.

The top row has eight numbered tabs: Wallet, Send, Receive, Swap, Outputs,
Node, Local and Miner. Press a number to open its pane. The row hides itself
when the window is too narrow for every tab, so no tab is cut off. The
interface speaks eight languages; `/lang` picks one and saves it to
`~/.xmrtui/lang`. See
[docs/wallet.md](docs/wallet.md#terminal-ui) for the keys and the panes.

## Layout

```
crates/xmrtui-core   keys, encrypted store, scanning, sends, daemon
                     transport, curated nodes, CypherGoat/GhostSwap swaps, headless
                     Session. No UI dependencies at all.
crates/xmrtui-tui    bin xmrtui — ratatui chrome, panes, key routing
crates/xmrtui-mcp    bin xmrtui-mcp — rmcp stdio server, thirteen tools
vendor/monero-simple-request-rpc   the 0.1.0 daemon transport, patched
                     for Cuprate's JSON-RPC quirks (`[patch.crates-io]`)
vendor/monero-daemon-rpc           0.2.0 daemon RPC types, patched to encode
                     `get_outs.bin` and `get_output_distribution.bin` amounts as `u64`
vendor/cuprate-address-book        Cuprate peer store, patched to load
                     `monerod`-format `ban_list.txt` (`CUPRATE_BAN_LIST`)
relay/               xmrtui-relay — standalone swap relay, built and
                     deployed separately from the client workspace
```

The rule that keeps this useful: **anything needing a screen lives in
`xmrtui-tui`.** If it lands in `xmrtui-core` it is usable by both front
ends, which is the whole point of the split.

## Build and run

```bash
# TUI — release: scanning is CPU-bound
cargo run --release -p xmrtui-tui

# MCP server
cargo build -p xmrtui-mcp && ./target/debug/xmrtui-mcp

# tests
cargo test --workspace
```

For a one-line install instead of a checkout, see [Install](#install).

Anything past a smoke test wants `--release`: scanning is CPU work in
monero's curve arithmetic, and an unoptimised build measured about 14×
slower than an optimised one on the same node (1.5 vs 21 blocks/s). The
network is not the limit — it is the second thing to blame.

## The local node, and AGPL

`xmrtui` can run a Cuprate node from inside the TUI: the `local` row in the
Node pane, `/connect local`, or `--local-node` at launch. The flag starts the
node on the open wallet's network and keeps the current daemon until the local
tip catches up, so a fresh mainnet node does not replace a working connection
while it syncs. `/local` opens the node's own pane — state, height against the
tip, sync rate, database size, tx pool, how long it has been up, its chain and
log paths, and the RPC error when it answers nothing — and `enter` there
starts or dials it. The peer count reads `peers unknown`: cuprated's `get_info`
fills the connection counters with placeholders for now, so the pane says it
did not measure them instead of showing a zero; its `status` command and the
log below still report the connections it actually has.

`/service install` moves that node out of the TUI and into a background
user service (systemd user unit on Linux, `launchd` agent on macOS,
Task Scheduler logon task on Windows): the same binary in its child
mode, the same config, data directory and RPC port, enabled and started
for the user and still running after the TUI exits (and at login). `s` on `/local` installs it (and reports it once it is
installed), the pane's `service` row shows the live state systemd reports,
and a bare `/service` says whether it is installed, enabled and running. A
running unit gets the same rows a child does — state, height, rate, size, tx
pool, version and the steps from cuprated's own tracing files, since the
unit's stdout is in the journal — but `x` only stops a child; a unit is
stopped with `systemctl --user stop`.
`/service remove` stops, disables and deletes the unit while keeping the
chain. The two modes are alternatives: installing
refuses while a node already answers on that RPC port, so stop the child
with `x` on `/local` first. Starting or connecting the local node then dials
the service instead of spawning a second process.

### Watch-only background notifications

If you want desktop payment alerts while the TUI is closed without ever
leaving spend keys unattended, run `/watch enable [mins]` from inside
your unlocked wallet. It automatically creates a separate **watch-only**
copy (view key only, never the spend key) with a random `0600` password
file and installs a background timer (systemd user timer on Linux,
`launchd` agent on macOS, Task Scheduler on Windows) that runs
`xmrtui --watch-sync` every few minutes (default 3m). Each tick scans
new blocks, sends a privacy-preserving desktop notification
(`notify-send` on Linux, `osascript` on macOS, Windows Toast on Windows;
set `XMRTUI_NOTIFY_AMOUNT=1` to include amounts), and exits immediately.
`/watch` checks status and `/watch disable` removes the timer and
managed watch-only files.

The node is a process, not a setting of the wallet: locking the wallet,
reopening it, or pointing the wallet at a remote node leaves it syncing. It
stops only when you say so (`x` on `/local`) or when the TUI exits. Below the
numbers the pane shows the last lines of the child's own log, so the steps a
node only reports in text — peer connections, the syncer, cache
initialisation, block downloads, a failed launch — are visible while they
happen.

`o` on `/local` lists **every** setting in `cuprate.toml`, not a curated
subset, and edits the value in place while leaving the file's comments alone.
The file is created with cuprated's full documented config, so an option this
UI has never heard of is one line away. Changes apply on the next start.

Against that same node, `/miner` solo-mines to the wallet's primary address.
Cuprated's `get_block_template` is still an upstream `todo!()` — a bare
HTTP 500 — so when the daemon refuses, xmrtui builds the template itself
from `get_miner_data` plus one header lookup for the RandomX seed, and
submits through `submit_block` either way; monerod's daemon-built template
is tried first and unchanged. RandomX worker threads (every core but two,
or `/miner N`) search its nonce space. Templates rotate as the tip moves, so a run only stops
when you stop it. Enter starts and stops; the pane shows the phase, live
workers, per-thread hashrate, template height, difficulty, reward, seed and
previous hashes, hashes and totals, expected wait, elapsed times, blocks
found or refused, and the last accepted block. RandomX is the same
`randomx-rs` build the node already links — no new C++. A public node that
refuses mining RPCs says so in the pane, footer, and `/debug` (with the
HTTP status and the daemon's answer in the message); your own node
(`/local` or `/service`) is the one to mine against.

The wallet syncs through the node as through any daemon, bulk block downloads
included. cuprated answers a JSON-RPC *batch* with a plain-text error, which
`monero-daemon-rpc` treats as an unreachable node; the transport is patched in
`vendor/monero-simple-request-rpc` to report batches as unsupported over that
one probe, so nothing else about the connection changes. Cuprated's JSON
routes also require `Content-Type: application/json` (415 without it), which
the same patch now sends; without that, block 0 and the per-block fallback
failed even though the bulk path worked.

It is one binary. The TUI re-executes itself as the node child, with the node
in its own process for crash isolation and a clean SIGTERM shutdown; there is
nothing extra to install or download.

`cuprated` is linked into the binary, so every build is **AGPL-3.0**, not MIT.
Starting the node is opt-in at runtime, but the licence applies either way. The
full text is in [`LICENSE`](LICENSE), and each release tarball ships a copy.

Mainnet is a ~200-300 GB, multi-day sync; cuprated 0.1.0-preview has no pruning
and cannot import a monerod database. Test on stagenet first. Settings live in
`~/.config/xmrtui/cuprate.toml` (created once with cuprated's documented
config, never rewritten except by your own edits), chain data in
`~/.xmrtui/cuprate/`, and the child's log in `~/.local/state/xmrtui/`. The
network and data directories in that file are set by xmrtui from the open
wallet; everything else is read as written. The child's log rotates to a
single `.1` file at 8 MiB on start, and cuprated's own log directory is
capped at 256 MiB at launch (a debug-level fast sync once wrote 3.9 GB in a
day).

This has been run, not just built: a full mainnet chain was synced to the tip
on disk and checked block-for-block at the start, middle and end (headers from
genesis, full bodies present, hash matching another explorer), `/local` was
read live against that node, and a wallet backfilled through it from block 0
with no transport errors — roughly 2,300 blocks/s near genesis, ~300 near the
2.2M mark. Sending through a Cuprate node and its ring lookups are the parts
not yet exercised end to end.

## Seed passphrases

A Monero wallet can be created with a seed passphrase (wallet2 calls it
the seed offset): the same 25 words then encode a different spend key,
so the words on their own restore a different, empty wallet. xmrtui
handles them behind a feature, because the offset is a CryptoNight v0
hash:

```bash
cargo build --release -p xmrtui-tui --features seed-passphrase
```

With the feature the create and restore forms grow a masked `passphrase`
field, and a wallet created with one says so on the backup screen — the
words alone are not the backup then. Without it the field is absent, and
core refuses a passphrase rather than silently deriving a wallet from
words it cannot decode.

The feature links Monero's own C through `cryptonight-rs`, so that build
needs a C compiler and an x86_64 CPU with AES-NI. The default build stays
Rust-only and portable.

Wallets live in `~/.xmrtui/wallets/<name>.xmrw`; local node data in
`~/.xmrtui/cuprate/`.

## The agent interface

`xmrtui-mcp` speaks MCP over stdio. Configuration is **environment only**
— an MCP server is spawned by a client and never sees a command line.

| Variable | Meaning |
| --- | --- |
| `XMRTUI_WALLET` | path to a `.xmrw` file, or a bare wallet name |
| `XMRTUI_PASSWORD_FILE` | file holding the password — **preferred** |
| `XMRTUI_PASSWORD` | password inline (visible in `/proc/<pid>/environ`) |
| `XMRTUI_NETWORK` | `mainnet` \| `stagenet` \| `testnet` |
| `XMRTUI_DAEMON` | daemon URL, default `http://127.0.0.1:18081` (may carry `user:pass@`) |
| `XMRTUI_DAEMON_LOGIN` | `user:pass` when the node wants a login |
| `XMRTUI_TOR_SOCKS` | SOCKS5 endpoint for Tor, default `127.0.0.1:9050` |
| `XMRTUI_MAX_SEND` | per-send cap in XMR for `send` (`0` = refuse all; neither cap set refuses all — see below) |
| `XMRTUI_DAILY_CAP` | rolling 24h cap in XMR over broadcast sends |
| `XMRTUI_ALLOW_UNCAPPED_SEND` | `1` opts into sends with no caps (default: refuse-all when no caps are set) |
| `XMRTUI_ALLOWLIST` | comma/whitespace-separated destination addresses permitted for `send` |
| `XMRTUI_ALLOWLIST_FILE` | file with one permitted destination address per line (`#` comments ignored) |
| `XMRTUI_SEND_COOLDOWN_SECS` | minimum seconds between broadcast sends |
| `XMRTUI_AUDIT_LOG` | path to a JSONL file recording `send` calls (including refusals) |
| `XMRTUI_MCP_READS` | `1` enables wallet read tools (`get_balance`, `get_address`, `list_addresses`, `list_transactions`, `new_subaddress`, `get_keys`, `get_tx_key`, `check_tx_key`); default off |
| `CYPHERGOAT_API_KEY` | CypherGoat swap key (process environment; `.env` loading is disabled per ADR-0004) |
| `GHOSTSWAP_PUBLIC_KEY` + `GHOSTSWAP_SECRET` | GhostSwap partner pair for the `ghostswap` rail (`/set swap ghostswap` or MCP `rail`); both required in process environment |
| `XMRTUI_RELAY` | swap relay base URL instead of a key; `direct` turns one off |

A missing wallet is not fatal. The server still starts and every tool
says why it cannot work, which an agent can read and act on — better
than a server that dies during the handshake.

### Quick setup

1. **Build the server:**

```bash
cargo build --release -p xmrtui-mcp
```

2. **Store the wallet password in a `0600` file** (preferred over inline `XMRTUI_PASSWORD`):

```bash
printf '%s' 'your-wallet-password' > ~/.xmrtui/pass && chmod 600 ~/.xmrtui/pass
```

3. **Close `xmrtui` TUI on that wallet.** Wallet files hold an exclusive
   lock — `xmrtui-mcp` refuses to open a wallet while the TUI (or another
   `xmrtui-mcp` instance) has it open.

4. **Add the server to your MCP client** (Claude Desktop, Cursor, OpenCode,
   etc.) and restart the client. `XMRTUI_MCP_READS=1` is required for any
   wallet read tool; `XMRTUI_DAEMON` always defaults to `http://127.0.0.1:18081`,
   so set it explicitly for stagenet (`38081`), testnet (`28081`), or a remote
   node:

```json
{
  "mcpServers": {
    "xmrtui": {
      "command": "/home/you/Projects/xmrtui/target/release/xmrtui-mcp",
      "env": {
        "XMRTUI_MCP_READS": "1",
        "XMRTUI_WALLET": "main",
        "XMRTUI_PASSWORD_FILE": "/home/you/.xmrtui/pass",
        "XMRTUI_DAEMON": "http://node.sethforprivacy.com:18089",
        "XMRTUI_MAX_SEND": "0.1",
        "XMRTUI_DAILY_CAP": "0.5",
        "CYPHERGOAT_API_KEY": "…"
      }
    }
  }
}
```

5. **Verify it works:** call `get_address` from your client (or run
   `npx @modelcontextprotocol/inspector /path/to/xmrtui-mcp` and set the
   `XMRTUI_*` variables in the Inspector's Environment Variables panel).
   Note that `send` stays disabled until `XMRTUI_MAX_SEND` / `XMRTUI_DAILY_CAP`
   (or `XMRTUI_ALLOW_UNCAPPED_SEND=1`) is set.

### Tools

| Tool | Effect |
| --- | --- |
| `get_balance` | read-only. Syncs toward the tip first, bounded. |
| `get_address` | read-only, no sync. The main address, straight from the keys. |
| `list_addresses` | read-only. Main plus every handed-out or chain-used subaddress, with label and unspent balance. Syncs first, bounded. |
| `new_subaddress` | **hands out a fresh receive address** and saves the wallet. Syncs first so a chain-used index is not reissued. |
| `list_transactions` | read-only. Newest first (pending sends first), with notes and fees. `limit` (default 50, cap 500) and `kind` (`in`/`out`) narrow it. Syncs first, bounded. |
| `get_keys` | read-only, no sync. Address, network, view key, spend key (`null` if watch-only), `view_only`. Sensitive: call only when the owner asked for a key export. |
| `get_tx_key` | read-only, no sync. The per-transaction key for a send this wallet built, plus its history row when present. Incoming payments have none. |
| `check_tx_key` | read-only proof check against the chain: `txid`, `tx_key`, `address` in, amount, height, confirmations and `pending` out. Needs a connected daemon. |
| `validate_address` | read-only, no sync, no network. Validates base58 checksum, network, and address type (`standard`/`subaddress`/`integrated`); works even when `XMRTUI_MCP_READS` is off. |
| `quote_swap` | read-only. Best rate plus the provider list with each provider's identity-verification level. |
| `create_swap` | **creates an order** and returns the deposit address. Nothing moves until funds are sent there. |
| `swap_status` | read-only. With `order_id`, asks the rail for live swap status; without `order_id`, lists saved TUI order metadata (no addresses). |
| `send` | **moves real XMR.** Optional `from` picks one source address (`all`, `main`, `N`, `account/minor`) and returns change there. Checked against the caps, then syncs so the 10-block lock uses the current tip. Irreversible. |

`create_swap` and `send` have no confirmation step. The owner-set
spend caps (`XMRTUI_MAX_SEND`, `XMRTUI_DAILY_CAP`) bound what `send`
can move: reported under `caps` in `get_balance`, enforced before
any sync, and a refusal names the cap. Only sends that broadcast
count toward the daily total — retries and refusals don't. With
neither cap set, `send` refuses everything unless the owner opts in
with `XMRTUI_ALLOW_UNCAPPED_SEND=1`, and the wallet read tools stay
off until `XMRTUI_MCP_READS=1` — an unconfigured server is not an
open wallet. Size the wallet for the caps, and start on stagenet.
`get_keys` is the most sensitive read tool — the view key sees every
payment and the spend key moves the funds — so the server instructions
limit it to owner-requested key exports.

Balances are bounded by a batch cap (`SCAN_BATCH` × `SCAN_BATCHES` in
`crates/xmrtui-mcp/src/main.rs`), so a first sync of the whole chain can
never hold a tool call open indefinitely. A sync failure is reported
alongside the balances rather than instead of them — stale numbers with
a warning beat no answer.

Sync has two phases. The last `FAST_WINDOW` blocks are scanned first, so
a restore produces a recent balance in minutes instead of replaying the
chain for days; the older history is backfilled behind that window. That
window is 5,001 blocks and measured 15–22 blocks/s against public nodes
(so a few minutes for the window) over `FETCH_LANES` connections, in a
release build, against ~4 blocks/s on a single connection; the cost is
one request per block, which is what the JSON interface offers, so more
lanes are what buy speed.
While the gap is open the balance is provisional — `get_balance` says
`"partial": true` and sends are refused, because an old output, or a
spend of one, has not been seen yet.

## Headless use

`xmrtui_core::session::Session` is open → connect → sync → act, and is
the only place a wallet is unlocked without a human typing. It reads the
same environment described above, so scripts and the MCP server share
one configuration path.

```rust
let mut s = Session::from_env().await?;
s.sync(SCAN_BATCH, SCAN_BATCHES).await?;
println!("{} XMR", wallet::format_xmr_short(s.unlocked_balance()));
```

## Known gaps

- **A handed-out address past the lookahead costs a rescan.** Issuing
  index 201 on a wallet that has only scanned 200 deep widens the range
  and re-reads the chain from the restore height, because payments to
  that address may already be on chain. Inside the range, issuing is
  free.
- **No automatic recovery from a wrong range.** A scan that looks short
  is redone by hand with `/rescan <height>` or `/rescan <date>`; nothing notices on its own
  that a payment should have appeared unless it lands on the edge of the
  scanned range.
- **No human confirmation step on MCP writes.** `create_swap` and `send`
  execute directly when allowed by `XMRTUI_MAX_SEND`, `XMRTUI_DAILY_CAP`,
  `XMRTUI_ALLOWLIST`, and `XMRTUI_SEND_COOLDOWN_SECS` (or `XMRTUI_ALLOW_UNCAPPED_SEND=1`).
- **Pre-RingCT outputs cannot be spent.**
- See [`docs/missing-features.md`](docs/missing-features.md) for the full
  feature matrix beside `monero-wallet-cli` and Cake Wallet.

## Donations

xmrtui is free and has no account, telemetry or paid tier. If it has been
useful, the project address is

```
869qCzHTLkJEX4Q9B1KK8sdFroX1FQt1hWgojzVjSsAwDFrESZox3DeCGDNwcQTtR74jwawfAkKYh3WzHLPXT8C93XCtos6
```

or type `/donate` in the app to tip from the wallet (or just to get the
address as a QR code).

## Testing

`cargo test --workspace` covers amounts and seeds (including a
wallet2-compatible vector), node-list resolution, layout via
`TestBackend`, and key routing — so a shortcut that eats a keystroke a
buffer needed fails as a test instead of as a mistyped address.

## Slash commands

Typing `/` lists them. The commands that change wallet state beyond a
pane: `/save` writes the wallet now (the scan checkpoints on its own every
`SAVE_EVERY` and 2,000 blocks), `/rescan <height|date>` moves the scan
cursor back to that height (or to the block before that date) and reads
forward again, and `/note [text]`
writes a memo onto the selected transaction. Outputs found
before are kept — ingest de-duplicates — so a rescan costs time, not a
balance. A batch already fetched when the rescan lands is dropped
instead of being applied to the new cursor.

A note is stored in the wallet file keyed by transaction hash, not by
row: a rescan or a reopened wallet finds it again, and it never stands in
for the wallet's own label. `/note` with no text clears it; the detail
screen shows it under the label, wrapped.

`/find [text]` narrows the activity list to rows whose hash, label,
address, height, amount or note contains the text. The card then reads
`3 of 40` so a filter never looks like a lost history, and esc — or a
bare `/find` — puts the whole list back. The filter is a view, not a
change to the wallet.

`/export [path]` writes that list as CSV for accounting: direction,
amount, fee, height, RFC 3339 UTC time, txid, address and note. A bare
`/export` writes `~/.xmrtui/exports/history-<unix>.csv`, mode 0600, and
an existing path is refused rather than replaced. Fields are quoted only
when RFC 4180 requires it; a fee or a time the wallet does not know is an
empty field, never a zero.

`/fiat cad` puts `1 XMR ≈ CA$123.40` in the title bar, right aligned,
and prices the hero balance too: under `14.4831 XMR` the same rate reads
`≈ CA$1,787.27`, and one `CA$144.32` beside every amount in the activity
list. Every currency in the table works, by code or by name
(`/fiat canadian dollar`), and dollar currencies keep their own prefix so
CAD never looks like USD. PYG has no CoinGecko pair; it is crossed through
USD via open.er-api.com. A bare `/fiat` opens the whole list, each row
showing the prefix it would print, with USD on top: typing `cad` or
`canadian` narrows it to the match, `^s` reorders it by code, and `^p`
pins a currency you use often just under the dollar (plain `p` and `s`
do both too, once the search can no longer use them). Both `pin` and
`sort` in the hint are clickable, and so is the `☆` beside a row: click it
to pin a currency found by typing without leaving the list. The bottom bar
shows those keys while the list is open, since the dashboard's are not live
under it. It quotes USD
by default; `/fiat off` makes no
request at all, since a price API learns who is asking. The command
works on the welcome screen too, before a wallet is open. Quotes are
cached for five minutes in memory (`POLL_SECS = 300`) and the last successful rate per currency
in `~/.xmrtui/price-cache`, so a restart or currency switch shows the
previous quote at once while one shared client refreshes it; failed
refreshes retry from 15 seconds up to five minutes, and XMR/USD/EUR fall
back to Kraken if CoinGecko is unavailable. A quote older
than 15 minutes says how old it is, on both labels, and an unreachable
API changes nothing — the last quote stays with its age rather than
turning into an error. Activity rows use the historical rate at block
time where CoinGecko's public 365-day window reaches; older rows (and
any currency when CoinGecko is unavailable) fall back to Kraken daily
candles, crossed through `open.er-api.com` for currencies other than USD
and EUR. Neither number is ever used to size a send. `f`
turns the quote off and back on with one key, for this session only;
`/fiat off` is the setting that outlives it.

`s` (or `/stealth on`) is for a screen somebody else can see: the balance
becomes `•••• XMR`, the address card, the activity amounts and the
receive address and QR are masked, and the fiat column goes with them.
Copies still copy the real address and sending is untouched — only the
picture changes. Bullets rather than a same-width scramble, so the mask
cannot give away how many digits a balance has; the rate in the title bar
stays, because a rate is public and a holding is not. It is never saved:
each run starts with the wallet visible.

An address is 95 base58 characters, which nobody compares by eye, so the
send pane echoes its first and last eight once it parses, and the copy
toast repeats them. Both ends as text, not a hash: the other tool — or
the payer reading their own screen — can compute the same eight without
this program. A typo gets no fingerprint, because one would lend it the
verification it does not have.

`/network [mainnet|stagenet|testnet]` shows or switches the active
network; bare `/network` opens a picker for the three.

`/fee [low|normal|elevated|priority]` picks what the next send pays for
speed; bare `/fee` opens a picker for the four, and the send pane names the
one in force. Enter on the send form does not guess: it builds the
transaction without signing or publishing it, and the review shows the
fee that build reported and the change it returns, separately. The fee
is the size of a real transaction times the node's rate for that
priority, so the number on the review is the number that gets paid —
Enter signs the very transaction that was quoted. The choice is
remembered in `~/.xmrtui/fee`, beside the theme, so it outlives the
session. A send also keeps the fee it paid and its signed bytes; the
transaction screen shows the fee and `c` copies the raw hex for a
transaction this wallet built, the hash for anything else. `o` on that
screen opens the hash in the explorer for the wallet's network (mainnet
or stagenet) through `$BROWSER`, `xdg-open` or `open`; there is none for
testnet, so the key says so rather than guess a URL. Confirmations count
the block itself and read `unknown` when no tip has been read — an
unread height is not zero confirmations.

A send this wallet built also keeps its per-transaction secret key. The
detail screen shows it, and `p` copies the triple a recipient can check
— `<txid> <tx key> <address>`; a batch copies the first two and says the
recipients' addresses are needed one per line. `/check <txid> <tx key>
<address>` asks the node for the transaction, re-derives the shared
secrets, matches the outputs against the address and opens the chain's
commitments, so the answer is the amount that address was actually paid
and how many confirmations it has. An incoming payment has no tx key:
only the sender ever knew it.

`/key-images export [path]` writes the spending wallet's key images,
sealed with ChaCha20-Poly1305 under its view secret key, to
`~/.xmrtui/exports/key-images-<unix>.keyimages` when no path is given
(mode 0600, never overwriting); a watch-only wallet cannot export.
`/key-images import <path>` decrypts the file in a watch-only wallet on
another machine, asks the connected node which images are spent, and
fills the real key image and spent flags into the matching outputs
(freezes and coin names follow the coin; unmatched records are
reported). Matching is by transaction hash plus output index, so scan
order does not matter, and no new wallet file section is needed. The
format is xmrtui's own, not monero-wallet-cli's binary export.

`^L` (or `/lock`) puts the keys away without quitting: the wallet is
closed, and the unlock form comes back with the same file's name in it,
asking for the password. `w` (or `^W`, or `/close`) does the same release
but returns to the wallet list, ready to open the same or another wallet;
`/open [name]` from an open wallet does the same release and opens that
picker in one step.
The password is not kept — unlocking derives the
keys again. Nothing needs remembering either, because the wallet locks
itself after five idle minutes, measured from the last keystroke, click or
paste rather than from the last repaint. `/set lock <seconds>` moves that
limit and `/set lock 0` turns it off. A lock saves what the scan applied
(if the wallet is free at that instant), then clears the activity list,
the send form and the log, so a screen left untouched shows no address and
no balance.

`/tor off|on|only` (also `/set tor off|on|only`) decides how daemons are
reached and survives a restart in `~/.xmrtui/tor`. A bare `/tor` reports
the mode and checks that the proxy is actually listening. `on` tunnels a
`.onion` daemon through the Tor SOCKS proxy (default `127.0.0.1:9050`, or `XMRTUI_TOR_SOCKS`) while
clearnet stays direct; `only` additionally refuses a clearnet daemon, so
nothing about the wallet leaves the machine outside Tor. Quotes and swaps
use the same proxy. Tor is not embedded, but switching Tor on — or
launching with it saved on and nothing answering — starts a proxy: the
system service first, then a private `tor` with its own state under
`~/.local/share/xmrtui/tor` and a log at `~/.xmrtui/tor.log`. The pid of a
proxy this app spawned is kept in `~/.xmrtui/tor.pid`, and `/tor off`
stops that one; a system Tor or a Tor Browser already listening is left
alone. While a Tor this app started is bootstrapping, the Node pane shows
its progress (`bootstrapping 45% (loading_descriptors)`) instead of only
up or down. With Tor on, four verified mainnet `.onion`
operators are in the node picker alongside the clearnet ones. `a` in the Node pane opens
an Add node card with separate host/URL, username and password fields
(the login is optional; a password requires a username), storing any
login and dialling the host on enter. `r` in the Node pane re-tests
every listed node at once and puts its latency and height in a `probe`
column, so a slow or stale node is visible before it is connected to.
The picker lists mainnet, stagenet and testnet together — the open
network first, the rest tagged `main`/`stage`/`test` — so picking a
stagenet node before opening a wallet switches and dials it in one go;
with a wallet open the pick says to lock first. `n` narrows the list to
one network at a time (every network, mainnet, stagenet, testnet, and
round again), which is what a screen too short for the whole catalogue
needs; the title says which filter is on, and the local row only appears
on the network the child would run on.

A node started with `--rpc-login user:pass` — or sitting behind a reverse
proxy with Basic auth — is reached with `/connect http://user:pass@host:18081`;
headless/MCP runs can hand the pair in `XMRTUI_DAEMON_LOGIN`. The login
is taken out of the URL before it is shown or saved, and kept per
`host:port` in `~/.xmrtui/node-auth` (mode 0600) so the saved node
reconnects without retyping. `~/.xmrtui/node` never holds it, and every
request the wallet makes — scanning, date and transaction lookups, pool
checks, mining — answers the node's Digest or Basic challenge. A wrong
login fails the connect with a 401 hint; an `.onion` node keeps its login
through the Tor bridge.

A node that dies mid-session is replaced automatically: when its tip
check fails, another curated node on the same network is dialled and
probed first, the switch is announced (`failed over to <url>, tip N`) and
the replacement is saved to `~/.xmrtui/node`. Candidates come from the
`r` probe results (healthy first, fastest first; unmeasured next; failed
last), at most three are tried, `.onion` rows are skipped while Tor is
off, and local addresses are neither left nor chosen. `/set failover off`
reports a dead node instead of replacing it. At unlock a saved node that
is down is still reported, not silently swapped.

`/send +` opens the batch form: one row per recipient, `^A` adds a row,
`^D` removes the selected one, and ↑↓ walk the rows. `/send amount
address [from <source>]` stays the one-payee form, and the form's `from`
field picks the source for either form (blank/`all`/`auto` = whole wallet,
`main`, `N` = account 0 subaddress N, `account/minor`); change returns
to the main address by default or to the chosen source. A batch is one
transaction, so it has one fee and one change output; the review lists
every recipient, the total they get, and the fee, and it says how many
there are. Rows are refused rather than half-sent: nothing is built until
every address parses and every amount is above zero, no address may appear
twice, and change returns to the source.

`/sweep <address> [from <source>]` empties the wallet or one source
address: every unlocked output (on that source, if given) goes to one
address, and the amount is solved by the wallet rather than typed, because
it is whatever the inputs leave after the fee. The fee and the amount
depend on each other, so the quote rebuilds until the two add up to the
inputs to the piconero — there is no value left as change. The review
says so in its heading, and shows the amount, the inputs and the fee;
Enter signs the very build that was reviewed. `/sweep <address> below
0.01` sweeps only outputs up to that size, which is how dust gets
consolidated; `/sweep <address> tx <txid>` sweeps only the unspent,
unlocked, unfrozen outputs created by that transaction. A sweep is
refused while the wallet is still backfilling (an output the scan has
not reached would be missing from the input set), and to the wallet's
own address (the change output already does that for free).

`/outputs` is the coin list: every unspent output with its amount, block,
name, address and state. `r` names the highlighted coin (kept by key
image, so it follows the coin through a rescan); `f` freezes or thaws it
and saves it to the wallet file, so it is left out of automatic sends and
sweeps until thawed; `s` picks it for the next send, and a pick is used
exactly as chosen — no extra output is added to cover the amount or fee.
Picks live for the session; names and freezes survive a rescan and a
restart.

`/donate [amount]` (or `/tip`) is a tip form: type an amount (XMR or
fiat, converted at the loaded quote) on the card, and Enter sends it to
the project's mainnet address through the normal review — the address is
fixed and the quote, fee and change are shown before the second Enter
signs and broadcasts. The QR carries the same amount, so a phone can pay
the same tip. `^c` copies the address. The card can be read before a
wallet is open, but paying needs one unlocked.

Every screen renders as text, no terminal required:

```bash
cargo test -p xmrtui-tui shot -- --nocapture --ignored
```
