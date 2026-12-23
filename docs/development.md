# Development and Operations Reference

Complete code-verified reference of environment variables, files on disk, CLI flags, slash commands, MCP tools, relay endpoints, and developer workflows for `xmrtui`.

## Build, test, and quality commands

Requires a stable Rust toolchain. Release builds are strongly recommended for scanning (`--release` measured ~14x faster than debug on curve math).

```bash
# Type-check and build
cargo check --workspace
cargo build --release --locked -p xmrtui-tui -p xmrtui-mcp

# Optional seed passphrase support (requires C compiler + x86_64 AES-NI)
cargo build --release -p xmrtui-tui --features seed-passphrase

# Run offline test suites
cargo test --workspace -- --skip live
cargo test --manifest-path relay/Cargo.toml

# Render every TUI screen as text snapshots (no terminal required)
cargo test -p xmrtui-tui shot -- --nocapture --ignored

# Lint, format, rustdoc, and security audit
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo clippy --manifest-path relay/Cargo.toml --all-targets
cargo doc --workspace --no-deps
cargo audit
cargo audit --file relay/Cargo.lock
```

`Taskfile.yml` wraps common tasks (`task ci`, `task test`, `task lint`, `task release`, `task run-local`).

## CLI flags and submodes

### `xmrtui` (`crates/xmrtui-tui/src/main.rs:528-552`)

| Flag / Submode | Visibility | Effect |
| --- | --- | --- |
| `-h`, `--help` | Public | Print usage and exit `0` (works without a TTY). |
| `-V`, `--version` | Public | Print `xmrtui <version>` and exit `0`. |
| `--local-node` | Public | Force local Cuprate node startup on first wallet unlock. |
| `--no-local-node` | Public | Suppress automatic local node startup for this run. |
| `--no-auto-update` | Public | Skip automatic update check on launch for this run. |
| `--xmrtui-cuprate-node <network> <config>` | Internal | Re-exec child mode: runs embedded `cuprated` with `umask 0027` and exits with node exit code. |
| `--watch-sync` | Internal | Headless one-shot watch-only sync and desktop notification pass invoked by the OS watch timer. |

Note: there is no `--tor` CLI flag. Tor routing is configured via `/tor` or `/set tor` and persisted in `~/.xmrtui/tor`.

### `xmrtui-mcp` (`crates/xmrtui-mcp/src/main.rs`)

- `-h` / `--help` and `-V` / `--version` print to stdout and exit before starting MCP stdio JSON-RPC.
- All runtime configuration is environment-only.

## Environment variables

### Wallet, daemon, and session (`xmrtui-core`, `xmrtui-mcp`, `watch`)

| Variable | Default | Used by | Purpose |
| --- | --- | --- | --- |
| `XMRTUI_WALLET` | — | `session`, `mcp`, `watch` | Path to a `.xmrw` file or bare wallet name under `~/.xmrtui/wallets/`. |
| `XMRTUI_PASSWORD_FILE` | — | `session`, `mcp`, `watch` | Path to file holding wallet password (preferred over inline env var). |
| `XMRTUI_PASSWORD` | — | `session`, `mcp` | Inline wallet password (visible in process environ; use `XMRTUI_PASSWORD_FILE` instead). |
| `XMRTUI_NETWORK` | `mainnet` | `session`, `mcp`, `watch` | `mainnet`, `stagenet`, or `testnet`. |
| `XMRTUI_DAEMON` | `http://127.0.0.1:18081` | `session`, `mcp`, `watch` | Daemon RPC URL (may contain `user:pass@`). |
| `XMRTUI_DAEMON_LOGIN` | — | `node_auth`, `mcp` | Fallback `user:pass` daemon login if host is not in `~/.xmrtui/node-auth`. |
| `XMRTUI_TOR_SOCKS` | `127.0.0.1:9050` | `tor` | Tor SOCKS5 proxy address. |
| `XMRTUI_NOTIFY_AMOUNT` | `false` | `watch` | `1`/`true`/`yes`/`on` includes received XMR amounts in desktop watch notifications. |
| `CREDENTIALS_DIRECTORY` | — | `watch` | Systemd `LoadCredential` directory (`$CREDENTIALS_DIRECTORY/password`). |

### MCP policy and auditing (`crates/xmrtui-mcp/src/main.rs`, `wallet/mod.rs`)

| Variable | Default | Purpose |
| --- | --- | --- |
| `XMRTUI_MCP_READS` | off | Set to `1` to enable the 8 wallet read tools (`get_balance`, `get_address`, `list_addresses`, `list_transactions`, `new_subaddress`, `get_keys`, `get_tx_key`, `check_tx_key`). |
| `XMRTUI_MAX_SEND` | unset (refuse all) | Per-transaction send cap in XMR (`0` refuses all). |
| `XMRTUI_DAILY_CAP` | unset (refuse all) | Rolling 24h fee-inclusive send cap in XMR over broadcast sends. |
| `XMRTUI_ALLOW_UNCAPPED_SEND` | off | Set to `1` to allow sends when neither cap is configured. |
| `XMRTUI_ALLOWLIST` | — | Comma/whitespace-separated permitted destination addresses for `send`. |
| `XMRTUI_ALLOWLIST_FILE` | — | File with one permitted destination address per line (`#` comments ignored). |
| `XMRTUI_SEND_COOLDOWN_SECS` | `0` | Minimum seconds between broadcast sends. |
| `XMRTUI_AUDIT_LOG` | — | Path to JSONL audit log recording every `send` attempt and refusal. |

### Swaps (`crates/xmrtui-core/src/swap.rs`)

| Variable | Default | Purpose |
| --- | --- | --- |
| `XMRTUI_RELAY` | `https://swap.cypher-punks.com` | Swap relay base URL; set `direct`, `off`, or `none` to call CypherGoat directly. |
| `CYPHERGOAT_API_KEY` | — | Direct CypherGoat Bearer API key (legacy fallback: `CypherGoat_API`). |
| `CYPHERGOAT_AFFILIATE` | `CGE4907244` | Affiliate code for direct CypherGoat calls (fallback: `CYPHERGOAT_REF`). |
| `GHOSTSWAP_PUBLIC_KEY` | — | GhostSwap partner public key (requires `GHOSTSWAP_SECRET`). |
| `GHOSTSWAP_SECRET` | — | GhostSwap partner secret (requires `GHOSTSWAP_PUBLIC_KEY`). |

Note: `swap::load_key_from_dotenv()` is a no-op (ADR-0004). Supply swap keys through the process environment.

### Relay server (`relay/src/lib.rs`, `relay/src/main.rs`)

| Variable | Default | Purpose |
| --- | --- | --- |
| `CYPHERGOAT_API_KEY` | required | Upstream CypherGoat Bearer API key. |
| `RELAY_BIND` | `127.0.0.1:8099` | HTTP listen address (loopback default; `X-Forwarded-For` is trusted only from loopback peers). |
| `RELAY_UPSTREAM` | `https://api.cyphergoat.com` | Upstream aggregator base URL. |
| `RELAY_AFFILIATE` | `CGE4907244` | Affiliate code injected server-side on `/swap`. |
| `RELAY_SOURCE` | `xmrtui` | `source` parameter injected server-side on `/swap`. |
| `RELAY_RATE_LIMIT_PER_MIN` | `120` | Per-IP fixed 1-minute request limit (`0` disables). |

### Local node, TUI, Android, and installer

| Variable | Default | Used by | Purpose |
| --- | --- | --- | --- |
| `CUPRATE_BAN_LIST` | `~/.config/xmrtui/ban_list.txt` | `local` / `cuprate-address-book` | Path to `monerod`-format static IP/CIDR ban list (set in child process if unset). |
| `BROWSER` | — | `xmrtui-tui` | Preferred browser binary for opening block explorer links (`o`). |
| `XDG_CONFIG_HOME` / `XDG_DATA_HOME` / `XDG_STATE_HOME` | `~/.config`, `~/.local/share`, `~/.local/state` | `local`, `tor`, `os_unit` | Base XDG directories for Cuprate config/logs, private Tor data, and systemd user units. |
| `SSL_CERT_FILE`, `SSL_CERT_DIR`, `PREFIX` | — | `tor` (Android) | Termux/Android TLS root certificate discovery. |
| `XMRTUI_INSTALL_DIR`, `XMRTUI_VERSION`, `XMRTUI_REPO`, `GITHUB_TOKEN` | `~/.local/bin` (`$PREFIX/bin` on Termux), `latest`, `moralpriest/xmrtui` | `install.sh`, `update` | Release binary installer and auto-updater overrides. |
| `XMRTUI_NO_AUTO_UPDATE` | `false` | `update` | `1`/`true`/`yes`/`on` disables automatic update checks on launch. |
| `MINER_TEST_DAEMON` | `http://127.0.0.1:18081` | `miner` tests | Override daemon URL for ignored live mining tests. |

## Files on disk

| Path | Owner | Permissions | Contents |
| --- | --- | --- | --- |
| `~/.xmrtui/wallets/<name>.xmrw` (+ `.lock`, `.mcp-spend.{lock,jsonl}`) | `wallet`, `xmrtui-mcp` | `0600` | Encrypted `XMRWAL02` wallet file, lock marker, and cross-process MCP spend reservation lock/ledger. |
| `~/.xmrtui/restore-index` | `wallet` | `0600` | Plaintext `fingerprint -> earliest receive height`. |
| `~/.xmrtui/contacts` | `contacts` | `0600` | Address book (`<network>\t<name>\t<address>`). |
| `~/.xmrtui/node` | `xmrtui-tui` | default | Last connected daemon per network (`<network> <url>`), no logins. |
| `~/.xmrtui/node-auth` | `node_auth` | `0600` | JSON map `host:port -> [user, pass]` for Digest/Basic daemon auth. |
| `~/.xmrtui/tor` | `tor` | `0600` | Persisted Tor mode (`off`, `on`, `only`). |
| `~/.xmrtui/tor.pid`, `~/.xmrtui/tor.log` | `tor` | default | PID and log of app-spawned private `tor` process. |
| `~/.xmrtui/theme`, `fee`, `fiat`, `fiat-favorites`, `lang`, `local`, `auto-update` | `xmrtui-tui`, `update` | default | Saved UI preferences (theme, fee level, fiat quote + pinned codes, UI language, local-node auto-start, auto-update on/off). |
| `~/.xmrtui/price-cache` | `price` | default | TSV (`code\trate\tunix`, max 64 entries) last successful fiat rates. |
| `~/.xmrtui/swaps`, `~/.xmrtui/swap-save` | `swap` | `0600` / default | Saved swap order metadata (max 20 rows, no addresses) and opt-out flag. |
| `~/.xmrtui/exports/` | `xmrtui-tui` | `0600` files | Default output dir for CSV exports, `.xmrw` backups, and `.keyimages` exports. |
| `~/.xmrtui/watch-<net>.xmrw`, `watch-<net>.pass` | `watch` | `0600` | Auto-provisioned watch-only wallet copy and 32-byte random hex password. |
| `~/.xmrtui/crash.log` | `xmrtui-tui` | default | Append-only panic log. |
| `~/.xmrtui/cuprate/` | `local` | `0750`/`0640` | Embedded Cuprate chain DB (`fjall/`), cache, and pruned tracing logs (256 MiB cap). |
| `$XDG_CONFIG_HOME/xmrtui/cuprate.toml` | `local` | default | Comment-preserved Cuprate configuration file. |
| `$XDG_CONFIG_HOME/xmrtui/ban_list.txt` | `local` | default | Static MRL spy-node IP/CIDR ban list. |
| `$XDG_STATE_HOME/xmrtui/cuprated-<net>.log` (+ `.1`) | `local` | default | Cuprate child stdout/stderr log (rotated at 8 MiB). |
| `$XDG_DATA_HOME/xmrtui/tor/` | `tor` | default | Private `tor` DataDirectory and `torrc`. |
| OS service/timer units | `local`, `watch` | default | Linux: `$XDG_CONFIG_HOME/systemd/user/xmrtui-{cuprate,watch}-<net>.{service,timer}`; macOS: `~/Library/LaunchAgents/io.xmrtui.{cuprate,watch}.<net>.plist`; Windows: `~/.xmrtui/{cuprate,watch}-<net>.cmd`. |

## TUI inventory

- **Panes (9):** 8 numbered tabs (`1 Wallet`, `2 Send`, `3 Receive`, `4 Swap`, `5 Outputs`, `6 Node`, `7 Local`, `8 Miner`) plus `Debug` (`/debug` or `` ` `` drawer).
- **Languages (8, `crates/xmrtui-tui/src/i18n.rs`):** `en`, `es`, `fr`, `de`, `pt`, `ru`, `zh`, `ja` (persisted in `~/.xmrtui/lang`).
- **Themes (20, `crates/xmrtui-tui/src/theme.rs`):** `ember` (default), `tokyo-night`, `catppuccin`, `lumon`, `ethereal`, `everforest`, `gruvbox`, `miasma`, `hackerman`, `osaka-jade`, `kanagawa`, `nord`, `matte-black`, `vantablack`, `ristretto`, `retro-82`, `flexoki-light`, `rose-pine`, `catppuccin-latte`, `white`.
- **Slash commands (46, `crates/xmrtui-tui/src/cmd.rs`):** `/create`, `/restore`, `/open`, `/rm` (`/delete`), `/rename`, `/send`, `/sweep`, `/outputs` (`/coins`), `/account` (`/acct`, `/accounts`), `/receive`, `/request`, `/swap`, `/donate` (`/tip`), `/connect` (`/node`, `/nodes`), `/local` (`/cuprate`), `/service` (`/svc`), `/watch`, `/miner` (`/mine`), `/network`, `/theme` (`/themes`), `/lang` (`/language`), `/set` (`theme`, `fiat`, `lock`, `sound`, `tor`, `local`, `swap`, `swap-save`, `failover`, `key`), `/tor`, `/fiat`, `/sound`, `/stealth`, `/seed`, `/keys` (`/viewkey`, `/spendkey`), `/key-images` (`/keyimages`, `/key_images`), `/password`, `/lock`, `/close`, `/sort`, `/fee`, `/check`, `/note`, `/name`, `/find`, `/export`, `/backup`, `/copy`, `/save`, `/contact` (`/contacts`), `/rescan`, `/debug`, `/exit` (`/quit`, `/q`).

## MCP tools (13) and relay endpoints (4)

### `xmrtui-mcp` (`crates/xmrtui-mcp/src/main.rs`)

- **Gated by `XMRTUI_MCP_READS=1` (8 tools):** `get_balance`, `get_address`, `list_addresses`, `new_subaddress` (mutates cursor and saves), `list_transactions`, `get_keys` (sensitive private key export), `get_tx_key`, `check_tx_key`.
- **Available without `XMRTUI_MCP_READS` (4 tools):** `validate_address` (offline), `quote_swap`, `create_swap`, `swap_status`.
- **Gated by spend caps / `XMRTUI_ALLOW_UNCAPPED_SEND=1` (1 tool):** `send` (irreversible; checks caps, allowlist, and cooldown before syncing).

### `xmrtui-relay` (`relay/src/lib.rs`)

- `GET /healthz`: returns `ok` locally.
- `GET /estimate`: forwards query string to upstream `/estimate`.
- `GET /swap`: strips caller `affiliate` and `source`, injects configured `RELAY_AFFILIATE` and `RELAY_SOURCE`, forwards to upstream `/swap`.
- `GET /transaction`: forwards query string to upstream `/transaction`.

## Vendored patch and security audit maintenance

- Keep patches in `vendor/` minimal and documented in root `Cargo.toml`:
  - `vendor/monero-simple-request-rpc`: Cuprate batch probe fallback + `Content-Type: application/json` header.
  - `vendor/monero-daemon-rpc`: `u64` epee tags for `get_outs.bin` (`amount`) and `get_output_distribution.bin` (`amounts`).
  - `vendor/cuprate-address-book`: `monerod`-format `ban_list.txt` loading via `CUPRATE_BAN_LIST`.
- When upstream releases fix any of these, delete the matching `[patch]` entry and `vendor/` directory and run `cargo test --workspace`.
- Review `.cargo/audit.toml` whenever upgrading `cuprated`, `monero-oxide`, or `arti`; remove each ignored RustSec ID as soon as the upstream fix lands.
