# Architecture

`xmrtui` is a Rust workspace built around one shared core library (`xmrtui-core`) and two front ends (`xmrtui-tui` and `xmrtui-mcp`), paired with a standalone swap relay (`relay/`) and three minimally patched vendored crates (`vendor/`).

## Workspace layout

```mermaid
flowchart TD
    TUI["xmrtui-tui (bin: xmrtui)"] --> CORE["xmrtui-core (lib)"]
    MCP["xmrtui-mcp (bin: xmrtui-mcp)"] --> CORE
    CORE --> V1["vendor/monero-simple-request-rpc"]
    CORE --> V2["vendor/monero-daemon-rpc"]
    CORE --> CUP["cuprated (git dep)"]
    CUP --> V3["vendor/cuprate-address-book"]
    CORE -. "HTTPS / Tor SOCKS5h" .-> RELAY["relay/ (bin: xmrtui-relay)"]
    RELAY --> CG["api.cyphergoat.com"]
```

| Component | Path | Binary / Type | Responsibility |
| --- | --- | --- | --- |
| `xmrtui-core` | `crates/xmrtui-core` | Library | Keys, `XMRWAL02` wallet container, scanning, sends/sweeps, key images, headless `Session`, daemon auth, Tor routing, curated nodes, local Cuprate child/service, watch-only timer, solo/pool miner, price feeds, swaps, contacts, OpenAlias. Zero UI dependencies. |
| `xmrtui-tui` | `crates/xmrtui-tui` | `xmrtui` | Ratatui terminal interface, 9 panes (8 numbered tabs + Debug), modal cards/pickers, 20 themes, 8 languages, key/mouse routing, slash commands, hidden `--xmrtui-cuprate-node` and `--watch-sync` submodes. |
| `xmrtui-mcp` | `crates/xmrtui-mcp` | `xmrtui-mcp` | Stdio MCP server (`rmcp`) exposing 13 tools behind opt-in read gating (`XMRTUI_MCP_READS=1`), fail-closed spend caps, canonical allowlists, send cooldowns, and JSONL audit logging. |
| `xmrtui-relay` | `relay/` | `xmrtui-relay` | Independent Cargo workspace and container image. Stateless proxy in front of CypherGoat holding the API key and affiliate code with zero request logs. |
| Vendored crates | `vendor/` | Patched deps | `monero-simple-request-rpc`, `monero-daemon-rpc`, and `cuprate-address-book`, excluded from workspace lints and wired via `[patch]` in root `Cargo.toml`. |

## Module map

Line counts are verified at the time of writing (`wc -l crates/*/src/*.rs crates/*/src/*/*.rs relay/src/*.rs`).

### `crates/xmrtui-core`

| File | Lines | Key types and functions | Purpose |
| --- | ---: | --- | --- |
| `src/lib.rs` | 189 | `harden_process`, `mlock_slice`, `munlock_slice`, `home_dir` | Crate exports, OS memory/process hardening (`RLIMIT_CORE=0`, `PR_SET_DUMPABLE=0`, `PT_DENY_ATTACH`), canonical home directory resolution. |
| `src/wallet/mod.rs` | 7,451 | `OpenWallet`, `StoredOutput`, `HistoryEntry`, `FastScan`, `ScanPhase`, `SendSource`, `FeeLevel`, `SpendCaps`, `SendResult` | Wallet container (`XMRWAL02`), 18-section append-only payload codec, fast-window and backfill scanning, coin control, send/sweep drafting and signing, CSV export, restore index. |
| `src/wallet/keys.rs` | 394 | `Keys`, `parse_seed_words`, `new_random`, `from_seed`, `from_view_only` | Spend/view scalar derivation, 13-language mnemonic encode/decode, optional `seed-passphrase` CryptoNight v0 offset, subaddress generation. |
| `src/wallet/key_images.rs` | 420 | `KeyImageRecord`, `KeyImageImport`, `export_sealed`, `import_sealed` | View-key-sealed `XMRKI001` export/import for watch-only spend reconciliation. |
| `src/session.rs` | 405 | `Session`, `from_env`, `open`, `connect_with_timeout`, `sync`, `send` | Headless open -> connect -> sync -> act facade shared by `xmrtui-mcp` and `watch`. |
| `src/swap.rs` | 2,517 | `Rail`, `Asset`, `Quote`, `Rate`, `Trade`, `TradeStatus`, `SavedOrder`, `CypherGoat`, `GhostSwap`, `SwapRouter` | Swap quoting, order creation, status polling, EIP-681/BIP-21 deposit URIs, local order metadata (`~/.xmrtui/swaps`). |
| `src/local.rs` | 1,602 | `LocalNode`, `LocalInfo`, `ServiceState`, `Setting`, `launch`, `child_entry`, `install_service`, `refresh_ban_list` | Embedded `cuprated` child lifecycle (`--xmrtui-cuprate-node`), comment-preserving `cuprate.toml` editing, MRL ban list, log rotation (8 MiB) and dir pruning (256 MiB), OS background service install. |
| `src/miner.rs` | 1,499 | `Template`, `Found`, `Control`, `DatasetCache`, `StratumClient`, `StratumJob`, `fetch_template`, `build_template_local`, `spawn_workers`, `spawn_pool_workers` | Solo mining (`get_block_template` + `get_miner_data` fallback, `submit_block`), RandomX dataset cache and workers, Stratum TCP JSON-RPC client. |
| `src/price.rs` | 1,259 | `Price`, `HistSeries`, `quote`, `rate`, `historical_series`, `cached_quote`, `currency`, `all` | CoinGecko spot and 365-day historical quotes with Kraken USD/EUR fallback, 5-minute in-memory TTL, `~/.xmrtui/price-cache`. |
| `src/tor.rs` | 1,165 | `Mode`, `Bootstrap`, `mode`, `set_mode`, `dial`, `socks_connect`, `proxy_url`, `start_local`, `stop_local`, `bootstrap` | Tor mode persistence, SOCKS5h reqwest proxy, local TCP-to-SOCKS5 `.onion` bridge, system/private `tor` process management, Android CA root loading. |
| `src/watch.rs` | 830 | `TimerState`, `watch_entry`, `run_once`, `provision_watch_wallet`, `install_timer`, `remove_timer`, `notify_desktop` | Headless watch-only sync (`--watch-sync`), auto-provisioned watch-only wallet copy, OS timer setup (systemd, `launchd`, Task Scheduler), desktop notifications. |
| `src/node_auth.rs` | 682 | `Credentials`, `Endpoint`, `adopt`, `split`, `lookup`, `endpoint`, `verify` | Daemon URL credential stripping, `~/.xmrtui/node-auth` (`0600`) store, Basic and Digest auth challenge handling. |
| `src/contacts.rs` | 287 | `Contact`, `load`, `add`, `remove` | Network-scoped address book persisted to `~/.xmrtui/contacts`. |
| `src/nodes.rs` | 262 | `Remote`, `all`, `for_network_idx`, `resolve` | Static curated catalogue of mainnet (clearnet + 4 `.onion`), stagenet, and testnet nodes. |
| `src/os_unit.rs` | 197 | `systemctl`, `launchctl`, `schtasks`, `exec_arg`, `xml_escape` | Internal OS service and timer command/template helpers. |
| `src/openalias.rs` | 148 | `OpenAliasRecord`, `resolve`, `parse_txt` | DNS-over-HTTPS TXT lookup and OpenAlias XMR address extraction. |
| `src/time.rs` | 96 | `utc_ymd`, `rfc3339` | Timestamp conversion and RFC 3339 formatting. |
| `build.rs` | 65 | — | Android C++ runtime linking for RandomX. |

### `crates/xmrtui-tui`

| File | Lines | Purpose |
| --- | ---: | --- |
| `src/main.rs` | 9,864 | CLI parsing, process hardening, Tokio runtime, async workers (scan, tip heartbeat, failover, send/sweep, swap, price, local node, miner), event loop, platform integrations (OSC 52, audio, explorer, notifications). |
| `src/tui/mod.rs` | 10,773 | `App` state, `WalletView`, 9 pane renderers, modal cards, form builder, QR rendering, mouse hit-testing, stealth masking. |
| `src/tui/pickers.rs` | 778 | Interactive filterable list pickers (theme, language, fiat, fee, network, account, contact, swap asset, payout). |
| `src/cmd.rs` | 1,321 | Registry and parser for all 46 slash commands and aliases. |
| `src/i18n.rs` | 1,049 | 8 UI languages (`en`, `es`, `fr`, `de`, `pt`, `ru`, `zh`, `ja`) and `~/.xmrtui/lang` persistence. |
| `src/theme.rs` | 713 | 20 WCAG-tested color palettes, text clipping, number grouping, word wrapping. |
| `src/daemon.rs` | 50 | Thin helper wiring daemon transport options. |
| `src/render_tests.rs` | 6,532 | 187 `TestBackend` snapshot, layout, key-routing, and resize-fuzz tests. |

### `crates/xmrtui-mcp` and `relay/`

| File | Lines | Purpose |
| --- | ---: | --- |
| `crates/xmrtui-mcp/src/main.rs` | 2,112 | `rmcp` stdio server exposing 13 tools, read-tool gating, spend caps, allowlist canonicalization, cooldown, and JSONL audit log. |
| `relay/src/lib.rs` | 530 | Axum router (`/healthz`, `/estimate`, `/swap`, `/transaction`), per-IP fixed-window rate limiter, upstream forwarding with affiliate/source injection. |
| `relay/src/main.rs` | 74 | Relay server entrypoint reading env configuration and binding HTTP listener. |

## Core data and control flows

### 1. Unlock and two-phase sync (fast window + backfill)

```mermaid
sequenceDiagram
    participant U as User / Session
    participant W as OpenWallet (XMRWAL02)
    participant D as Monero Daemon (via tor::dial)
    U->>W: open(path, password)
    W->>W: Argon2id(header params, salt) + mlock
    W->>W: ChaCha20-Poly1305 decrypt (48B header as AAD)
    U->>D: latest_block_number() -> tip
    alt Fast window open (tip - FAST_WINDOW .. tip)
        U->>D: Parallel fetch_batch (FETCH_LANES=16, FETCH_CHUNK=250)
        D-->>U: Blocks near tip
        U->>W: Ingest outputs & spends (provisional balance)
    end
    loop Backfill gap (restore_height .. fast_lo)
        U->>D: Parallel fetch_batch
        D-->>U: Historical blocks
        U->>W: Ingest & deduplicate by key image / one-time key
        W->>W: Checkpoint save (0600 temp file + sync_all + rename)
    end
```

### 2. Quote, review, sign, and broadcast

```mermaid
flowchart LR
    IN["Send / Sweep input (XMR or fiat, optional OpenAlias, optional from source)"] --> GUARD{"Checks: unlocked, not watch-only, not partial sync, not self-sweep"}
    GUARD -->|"Pass"| SEL["UTXO selection (respects frozen outputs, picked set, 10-block unlock window)"]
    SEL --> RPC["Daemon RPC: get_fee_estimate + get_outs.bin decoys"]
    RPC --> DRAFT["Unsigned draft (exact fee + change to main or source)"]
    DRAFT --> REV["Review confirmation + wallet password (TUI)"]
    REV --> SIGN["Sign CLSAG / Bulletproofs+ + record tx_key"]
    SIGN --> BCAST["send_raw_transaction -> pending history row (height 0) + save"]
```

### 3. MCP agent request and policy gate

```mermaid
flowchart TD
    REQ["MCP JSON-RPC over stdio"] --> KIND{"Tool category"}
    KIND -->|"validate_address / quote_swap / create_swap / swap_status"| DIRECT["Execute without XMRTUI_MCP_READS"]
    KIND -->|"8 wallet read tools"| READGATE{"XMRTUI_MCP_READS == 1?"}
    READGATE -->|"No"| DENY1["Refuse (fail closed)"]
    READGATE -->|"Yes"| SYNC1["Bounded sync (SCAN_BATCH=500 x SCAN_BATCHES=40)"]
    KIND -->|"send"| POL["Policy gate (before sync): caps/uncapped opt-in, canonical allowlist, cooldown"]
    POL -->|"Refused"| AUDIT1["Append refusal to XMRTUI_AUDIT_LOG (JSONL)"]
    POL -->|"Allowed"| SYNC2["Bounded sync -> build & broadcast -> save"]
    SYNC2 --> AUDIT2["Append result to XMRTUI_AUDIT_LOG (JSONL)"]
```

### 4. Local Cuprate node, Tor routing, and swap relay

```mermaid
flowchart LR
    APP["xmrtui / xmrtui-mcp"] -->|"daemon URL"| TOR{"tor::mode()"}
    TOR -->|"off"| CLEAR["Direct HTTP(S) (refuses .onion)"]
    TOR -->|"on / only"| BRIDGE["Loopback TCP-to-SOCKS5 bridge (.onion) or socks5h reqwest proxy"]
    BRIDGE --> SOCKS["Tor SOCKS5 (127.0.0.1:9050 / XMRTUI_TOR_SOCKS)"]
    APP -->|"--xmrtui-cuprate-node or OS service"| CUP["Embedded cuprated (127.0.0.1 RPC)"]
    APP -->|"SwapRouter (default CypherGoat)"| RELAY["https://swap.cypher-punks.com (stateless relay)"]
    APP -->|"XMRTUI_RELAY=direct or GhostSwap"| API["api.cyphergoat.com / partners-api.ghostswap.io"]
```

## Storage formats

### Wallet container (`XMRWAL02`)

Location: `~/.xmrtui/wallets/<name>.xmrw` (mode `0600` on Unix, atomic temp-file write + `sync_all` + `rename`). Lock file: `<wallet>.xmrw.lock`.

| Offset | Size | Field | Notes |
| ---: | ---: | --- | --- |
| 0 | 8 B | Magic | `"XMRWAL02"` |
| 8 | 4 B | `m_cost` | `u32` LE, Argon2id memory in KiB (default `65536` = 64 MiB; max accepted `1048576`) |
| 12 | 4 B | `t_cost` | `u32` LE, Argon2id iterations (default `3`; max accepted `64`) |
| 16 | 4 B | `p_cost` | `u32` LE, Argon2id lanes (default `1`; max accepted `16`) |
| 20 | 16 B | `salt` | Fresh random per save |
| 36 | 12 B | `nonce` | Fresh random per save |
| 48 | var | `ciphertext || tag` | ChaCha20-Poly1305 ciphertext with the entire 48-byte header authenticated as AAD. Unexpected trailing bytes fail authentication/parsing. |

The decrypted payload uses an 18-section append-only layout (core scalars, outputs, seen keys, history, restore hint, start-at-tip flag, fast-scan bounds, subaddress coverage, history timestamps, subaddress handover cursor, tx fees/raw bytes, notes by txid, subaddress names, frozen key images, coin names, `tx_keys`, deleted accounts).

### Sealed key-image export (`XMRKI002` / legacy `XMRKI001`)

Location: `~/.xmrtui/exports/key-images-<unix>.keyimages` (mode `0600`, refuses overwrite).

- Layout: `"XMRKI002"` (8 B) `|| nonce` (12 B) `|| ChaCha20-Poly1305(view_secret_key, nonce, json, aad = "XMRKI002" || nonce)`. Legacy `"XMRKI001"` exports without AAD remain readable on import.
- Encrypted JSON payload contains format identifier, version, network, view public key identity check, and `(tx_hash, output_index, key_image)` records.

## Core constants

| Constant | Value | Location | Purpose |
| --- | --- | --- | --- |
| Argon2id default KDF | `65536 KiB`, `t=3`, `p=1` | `crates/xmrtui-core/src/wallet/mod.rs:109` | Wallet encryption key derivation |
| Argon2id max KDF bounds | `1048576 KiB`, `t=64`, `p=16` | `crates/xmrtui-core/src/wallet/mod.rs:114` | Upper bounds enforced on open |
| `FAST_WINDOW` | `5_000` blocks | `crates/xmrtui-core/src/wallet/mod.rs:60` | Near-tip priority scan window |
| `FETCH_LANES` | `16` | `crates/xmrtui-core/src/wallet/mod.rs:74` | Concurrent daemon block fetch lanes |
| `FETCH_CHUNK` | `250` blocks | `crates/xmrtui-core/src/wallet/mod.rs:74` | Blocks requested per fetch chunk |
| `UNLOCK_WINDOW` | `10` blocks | `crates/xmrtui-core/src/wallet/mod.rs:102` | Spendable output maturity confirmations |
| `SUBADDRESS_LOOKAHEAD` | `200` minors | `crates/xmrtui-core/src/wallet/mod.rs:153` | Minor subaddresses scanned ahead per account |
| `SUBADDRESS_ACCOUNTS` | `50` accounts | `crates/xmrtui-core/src/wallet/mod.rs:153` | Account indices pre-registered |
| `RESTORE_MARGIN` | `720` blocks | `crates/xmrtui-core/src/wallet/mod.rs:158` | ~1 day safety backoff on date restore |
| `SCAN_BATCH` / `SCAN_BATCHES` | `500` / `40` | `crates/xmrtui-mcp/src/main.rs:54` | Bounded sync cap per MCP tool call |
| `POLL_SECS` / `CACHE_TTL` | `300` s (5 min) | `crates/xmrtui-core/src/price.rs:23`, `:28` | Fiat quote cache TTL and poll interval |
| `STALE_AFTER` | `900` s (15 min) | `crates/xmrtui-core/src/price.rs:26` | Age threshold for stale fiat badge |
| `RELAY_RATE_LIMIT_PER_MIN` | `120` req/min | `relay/src/lib.rs:48` | Default per-IP relay rate limit |

## Known architectural boundaries and debt

See [`docs/review-report.md`](review-report.md) for the active findings list, including orchestration logic in `xmrtui-tui/src/main.rs` slated to move into `xmrtui-core` and decomposition plans for `wallet/mod.rs`, `tui/main.rs`, and `tui/mod.rs`.
