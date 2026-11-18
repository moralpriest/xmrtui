# xmrtui

A Monero wallet for the terminal, plus an MCP server that hands the same
wallet to an AI agent.

Two front ends over one core: `xmrtui` (TUI) and `xmrtui-mcp` (stdio MCP
server). Neither owns any wallet logic — `xmrtui-core` does.

## Layout

```
crates/xmrtui-core   keys, encrypted store, scanning, sends, daemon
                     transport, curated nodes, Trocador swaps, headless
                     Session. No UI dependencies at all.
crates/xmrtui-tui    bin xmrtui — ratatui chrome, panes, key routing
crates/xmrtui-mcp    bin xmrtui-mcp — rmcp stdio server, four tools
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

Anything past a smoke test wants `--release`: scanning is CPU work in
monero's curve arithmetic, and an unoptimised build measured about 14×
slower than an optimised one on the same node (1.5 vs 21 blocks/s). The
network is not the limit — it is the second thing to blame.

The root is a virtual workspace, so it has no features of its own. Name
the package when using the embedded node:

```bash
cargo build -p xmrtui-tui --features local-node
```

## The embedded node, and AGPL

`--features local-node` links `cuprated` in-process, which makes that
binary **AGPL-3.0**. Default builds are remote-only and stay MIT as
declared.

If you want Cuprate *and* a permissive licence, run it as a separate
sidecar process over RPC instead of linking it. Same functionality, the
licence boundary stays intact. Decide that before distributing binaries,
because it is not reversible for anyone who already has one.

Wallets live in `~/.xmrtui/wallets/<name>.xmrw`; embedded node data in
`~/.xmrtui/cuprate/<network>`.

## The agent interface

`xmrtui-mcp` speaks MCP over stdio. Configuration is **environment only**
— an MCP server is spawned by a client and never sees a command line.

| Variable | Meaning |
| --- | --- |
| `XMRTUI_WALLET` | path to a `.xmrw` file, or a bare wallet name |
| `XMRTUI_PASSWORD_FILE` | file holding the password — **preferred** |
| `XMRTUI_PASSWORD` | password inline (visible in `/proc/<pid>/environ`) |
| `XMRTUI_NETWORK` | `mainnet` \| `stagenet` \| `testnet` |
| `XMRTUI_DAEMON` | daemon URL, default `http://127.0.0.1:18081` |
| `TROCADOR_API_KEY` | aggregator partner key; swaps earn on this |
| `TROCADOR_MARKUP` | `0` \| `1` \| `1.65` \| `3` (empty = revenue share) |

A missing wallet is not fatal. The server still starts and every tool
says why it cannot work, which an agent can read and act on — better
than a server that dies during the handshake.

Example client entry:

```json
{
  "mcpServers": {
    "xmrtui": {
      "command": "/home/you/Projects/xmrtui/target/release/xmrtui-mcp",
      "env": {
        "XMRTUI_WALLET": "main",
        "XMRTUI_PASSWORD_FILE": "/home/you/.xmrtui/pass",
        "XMRTUI_DAEMON": "http://node.sethforprivacy.com:18089",
        "TROCADOR_API_KEY": "…",
        "TROCADOR_MARKUP": "1.65"
      }
    }
  }
}
```

### Tools

| Tool | Effect |
| --- | --- |
| `get_balance` | read-only. Syncs toward the tip first, bounded. |
| `quote_swap` | read-only. Best rate plus the provider list and KYC status. |
| `create_swap` | **creates an order** and returns the deposit address. Nothing moves until funds are sent there. |
| `send` | **moves real XMR.** Syncs first so the 10-block lock uses the current tip. Irreversible. |

`create_swap` and `send` have no confirmation step. An agent holding
this server can spend. Point it at a wallet sized for that, and start on
stagenet.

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

- **Subaddresses are for receiving, not for paying out of.** The receive
  screen hands out one subaddress per payer (`n`, or `/receive new`) and
  remembers which ones it gave away, so two payers can be told apart; each
  payment is tagged with its `0/n` in the activity list and counted on
  that address in the holdings list. `↑↓` (or the wheel) walks main and
  every address that exists — including ones a CLI wallet used before
  this app ever ran — and `c` copies the one on screen, so an address
  with history can be handed out again instead of a new one minted next
  to it. What is missing is the rest of what
  a full wallet does with them: change and spends come out of the
  aggregate balance, not the address chosen, and an address has no label
  beyond its index.
- **A handed-out address past the lookahead costs a rescan.** Issuing
  index 201 on a wallet that has only scanned 200 deep widens the range
  and re-reads the chain from the restore height, because payments to
  that address may already be on chain. Inside the range, issuing is
  free.
- **No automatic recovery from a wrong range.** A scan that looks short
  is redone by hand with `/rescan <height>`; nothing notices on its own
  that a payment should have appeared unless it lands on the edge of the
  scanned range.
- **No swap status tool.** The flow is quote → create → send, with no way
  to poll a trade to completion from an agent.
- **No spend gate.** See the warning above.

## Testing

`cargo test --workspace` covers amounts and seeds (including a
wallet2-compatible vector), node-list resolution, layout via
`TestBackend`, and key routing — so a shortcut that eats a keystroke a
buffer needed fails as a test instead of as a mistyped address.

## Slash commands

Typing `/` lists them. The two that change wallet state beyond a pane:
`/save` writes the wallet now (the scan checkpoints on its own every
`SAVE_EVERY` and 2,000 blocks), and `/rescan <height>` moves the scan
cursor back to that height and reads forward again. Outputs found
before are kept — ingest de-duplicates — so a rescan costs time, not a
balance. A batch already fetched when the rescan lands is dropped
instead of being applied to the new cursor.

Every screen renders as text, no terminal required:

```bash
cargo test -p xmrtui-tui shot -- --nocapture --ignored
```
