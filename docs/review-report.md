# Code Review Report

Full static and dynamic audit of the `xmrtui` repository (~52k LoC across `xmrtui-core`, `xmrtui-tui`, `xmrtui-mcp`, `relay/`, `vendor/`, and CI/install scripts). Every finding is verified directly against source code.

## Verification Baseline and Post-Fix Status

Post-fix verification on integrated commits `09ff2a2`, `1cdbf45`, `0722bab`, and `cfbec8f`:

- `cargo fmt --all -- --check` and `cargo fmt --manifest-path relay/Cargo.toml --all -- --check`: **clean**.
- `cargo clippy --workspace --all-targets -- -D warnings` and `cargo clippy --manifest-path relay/Cargo.toml --all-targets -- -D warnings`: **0 warnings**.
- `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`: **0 warnings** (all 3 prior warnings resolved).
- `cargo test --workspace -- --skip live` (default parallel mode, 2 consecutive runs): **480 passed, 0 failed** (`xmrtui-core`: 218 passed; `xmrtui-mcp`: 15 passed; `xmrtui-tui`: 247 passed, 1 ignored, 6 filtered; flaky parallel theme race resolved).
- `cargo test --manifest-path relay/Cargo.toml`: **12 passed, 0 failed**.
- `cargo test --manifest-path vendor/monero-simple-request-rpc/Cargo.toml --lib`: **2 passed, 0 failed**.
- `sh -n install.sh`: **clean**.
- Total offline tests: **494 passing, 0 failing** (+44 new regression tests).

### Remediation Status Summary

- **Critical (6/6 fixed):** C1 (`1cdbf45`), C2 (`0722bab`), C3 (`0722bab`), C4 (`1cdbf45`), C5 (`1cdbf45`), C6 (`0722bab`).
- **High (16/18 fixed):** H1–H3, H5–H7 (`1cdbf45`), H4 & H5 relay/vendor (`cfbec8f`), H9 (`09ff2a2`, `0722bab`), H10 (`09ff2a2`), H12–H18 (`0722bab`). Open: **H8** (publish/wire `xmrtui-swap` Tor v3 `.onion` URL once deployed), **H11** (split RPC fetches out of `&OpenWallet` mutex in send/sweep flows).
- **Medium (20/22 fixed):** M1–M5 (`09ff2a2`), M7–M9 (`cfbec8f`), M11–M17 (`1cdbf45`), M15 TUI & M18–M22 (`0722bab`). Open: **M6** (explicit wallet payload schema version), **M10** (upstream `cuprate-address-book` dynamic ban/anchor persistence).
- **Low (10/11 fixed):** L1, L3 (`09ff2a2`), L4–L5 (`cfbec8f`), L6–L9 (`1cdbf45`), L10–L11 (`0722bab`). Open: **L2** (surface best-effort restore-index write diagnostics).
- **Architectural Debt (2/5 fixed):** A3, A4 (`1cdbf45`). Open: **A1** (extract TUI sync/miner workers into `xmrtui-core`), **A2** (decompose `wallet/mod.rs`, `tui/main.rs`, `tui/mod.rs`), **A5** (RPC version discovery in `vendor/monero-daemon-rpc`).
- **Rustdoc (3/3 compiler warnings + 8/8 stale/misattached docs fixed):** `09ff2a2`, `1cdbf45`, `0722bab`.

## Top 10 Highest-Impact Findings

Ordered by security, funds safety, privacy, and crash impact:

| Rank | ID | Severity | Location | Summary |
| --- | --- | --- | --- | --- |
| 1 | C1 | Critical | `crates/xmrtui-core/src/miner.rs:277-318`, `:425-443` | Local solo-mining coinbase uses raw spend key, random `miner_key` bytes, and `view_tag: None`; mined blocks are consensus-invalid or unspendable. |
| 2 | C2 | Critical | `crates/xmrtui-tui/src/tui/mod.rs:2307-2377`, `:4582` | `/keys` card stays rendered (and copyable) over the locked screen after auto-lock, `^L`, `/lock`, or `/close`. |
| 3 | C3 | Critical | `crates/xmrtui-tui/src/main.rs:7790-7838` | `/keys` reveals and copies raw private spend and view keys with no password re-authentication. |
| 4 | C4 | Critical | `crates/xmrtui-core/src/miner.rs:1034-1042` | Stratum pool miner calls `TcpStream::connect` directly and bypasses `tor::mode()` completely in `tor only`. |
| 5 | C5 | Critical | `crates/xmrtui-core/src/tor.rs:260-263`, `:277` | `tor::is_loopback` matches `h.starts_with("127.")`, letting domains such as `127.attacker.com` bypass `tor only`. |
| 6 | C6 | Critical | `crates/xmrtui-tui/src/main.rs:9127` | Unchecked byte slice `&share.result_hex[..12]` panics on short or non-ASCII pool share responses. |
| 7 | H1 | High | `crates/xmrtui-core/src/local.rs:352-365`, `:963-1015` | Loopback-only unrestricted RPC is not enforced in `run_child` and is bypassable via TOML inline tables in `set_setting_at`. |
| 8 | H2 | High | `crates/xmrtui-core/src/watch.rs:464-485`, `local.rs:899`, `os_unit.rs:138` | Unescaped command/directive injection in Windows `.cmd` scripts, systemd units, and desktop notification scripts. |
| 9 | H3 | High | `crates/xmrtui-core/src/local.rs:963-1015` | Embedded Cuprate node ignores `tor::mode()` and connects P2P over clearnet during `tor only`. |
| 10 | H4 | High | `crates/xmrtui-mcp/src/main.rs:1279` | MCP daily spend cap has no cross-process lock or durable reservation ledger; concurrent MCP processes can bypass the 24h cap. |

---

## Findings by Severity

### Critical

#### C1. Locally built solo-mining coinbase creates unspendable or consensus-invalid outputs
- **Severity:** Critical
- **Location:** `crates/xmrtui-core/src/miner.rs:277-318`, `crates/xmrtui-core/src/miner.rs:425-443`
- **Issue and Impact:** When `get_block_template` fails (always on `cuprated`), `build_template_local` constructs a coinbase with three defects:
  1. `Output.key` is set directly to the wallet's raw public spend key (`CompressedPoint::from(spend_key)`), while `miner_key` in `tx_extra` (`0x01 || miner_key`) is 32 arbitrary random bytes instead of `r * G` (not even guaranteed to be a valid Ed25519 point). No Monero wallet can derive `H_s(8 * a * R || i) * G + B == B`, so any mined block reward would be permanently unspendable.
  2. `view_tag` is hardcoded to `None`, whereas Monero HF15+ (`major_version >= 15`) requires `txout_to_tagged_key` (`view_tag: Some(...)`) and uses a single coinbase output rather than decimal `decompose()`.
  3. An invalid point in `tx_extra` can cause `submit_block` or downstream scanners to reject the block after spending proof-of-work.
- **Concrete Fix:** Generate a random scalar `r`, encode `R = (r * G).compress()` in `tx_extra`, compute shared secret `D = 8 * r * A` from the parsed address public view key `A`, derive `P_0 = H_s(D || varint(0)) * G + B` and `view_tag_0 = H("view_tag" || D || varint(0))[0]`, and emit a single output for HF12+ with `view_tag: Some(view_tag_0)` for HF15+. Add a round-trip test proving `xmrtui-core::wallet` scans and spends the locally built coinbase.
- **Effort:** M

#### C2. `/keys` stays visible over the locked screen after auto-lock, `^L`, `/lock`, or `/close`
- **Severity:** Critical
- **Location:** `crates/xmrtui-tui/src/tui/mod.rs:2307-2377`, `crates/xmrtui-tui/src/tui/mod.rs:4582-4583`, `crates/xmrtui-tui/src/tui/pickers.rs:6-40`
- **Issue and Impact:** `App::lock` clears `pw_change`, `seed_card`, and `seed_words`, but omits `self.keys_card = None` (and also leaves `delete_account_card`, `account_picker`, `contact_picker`, `asset_picker`, `payout_picker`, `node_opts`, `out_picked`, `paid`, `paid_row`, and `notify_paid`). Because `draw()` checks `self.keys_card.is_some()` before `!self.unlocked`, an open `/keys` card showing raw private spend and view keys in hex stays on screen after auto-lock or explicit lock, and `v`/`s` still copy those keys to the clipboard.
- **Concrete Fix:** Call `self.close_all_overlays()` inside `App::lock`, explicitly clear the remaining transient fields, and add a `render_tests.rs` regression test that locks the wallet while `keys_card` is open.
- **Effort:** S

#### C3. `/keys` reveals and copies private spend and view keys without password re-authentication
- **Severity:** Critical
- **Location:** `crates/xmrtui-tui/src/main.rs:7790-7838`, `crates/xmrtui-tui/src/main.rs:1585-1617`
- **Issue and Impact:** `/seed`, `/rm`, `/rename`, `/account delete`, and send broadcast all require the wallet file password, but `/keys` immediately displays private spend and view key hex and lets `s`/`v` copy them. Anyone at an unattended unlocked terminal before the 5-minute auto-lock can exfiltrate the spend key immediately.
- **Concrete Fix:** Gate `/keys` behind the same password verification card used by `/seed` (`spawn_blocking(check_password_path)` before revealing `KeysCard`).
- **Effort:** S

#### C4. Stratum pool miner bypasses Tor completely in `tor only` mode
- **Severity:** Critical
- **Location:** `crates/xmrtui-core/src/miner.rs:1034-1042`
- **Issue and Impact:** `StratumClient::connect` calls `tokio::net::TcpStream::connect(addr)` directly without inspecting `crate::tor::mode()`. In `tor only`, pool mining resolves the pool hostname via the OS clearnet DNS resolver and opens a direct clearnet TCP socket, leaking the user IP, pool operator, and Monero address.
- **Concrete Fix:** Inspect `crate::tor::mode()` in `StratumClient::connect`. Refuse `.onion` in `Mode::Off`; route `.onion` through `tor::socks_connect` in `Mode::On`; in `Mode::Only`, allow loopback direct and route non-loopback targets exclusively through `tor::socks_connect` (remote DNS via ATYP 3) or refuse non-onion pools consistently with `tor::dial`.
- **Effort:** S

#### C5. `tor::is_loopback` matches any hostname starting with `127.`, bypassing `tor only`
- **Severity:** Critical
- **Location:** `crates/xmrtui-core/src/tor.rs:260-263`, `crates/xmrtui-core/src/tor.rs:277`, `crates/xmrtui-core/src/tor.rs:503`
- **Issue and Impact:** `is_loopback` evaluates `h == "localhost" || h == "::1" || h.starts_with("127.")`. Any public DNS hostname starting with `127.` (for example `127.0.0.1.nip.io` or `127.attacker.com`) passes `is_loopback`, bypassing `Mode::Only` in `tor::dial_with` and causing a clearnet DNS lookup and TCP connection. `local_port` at `tor.rs:503` repeats the same prefix check.
- **Concrete Fix:** Parse `IpAddr` properly (as `local.rs:342` does): accept only `localhost` (case-insensitive) or `h.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())`.
- **Effort:** S

#### C6. Unchecked byte-slice panic in pool miner share handling
- **Severity:** Critical
- **Location:** `crates/xmrtui-tui/src/main.rs:9127`
- **Issue and Impact:** `format!("share {}", &share.result_hex[..12])` panics if `share.result_hex` is shorter than 12 bytes or contains a multi-byte UTF-8 boundary at byte 12.
- **Concrete Fix:** Replace with `theme::clip(&share.result_hex, 12)` or `share.result_hex.chars().take(12).collect::<String>()`.
- **Effort:** S

---

### High

#### H1. Loopback-only unrestricted RPC is not enforced at Cuprate launch and is bypassable in `set_setting`
- **Severity:** High
- **Location:** `crates/xmrtui-core/src/local.rs:352-365`, `crates/xmrtui-core/src/local.rs:399-413`, `crates/xmrtui-core/src/local.rs:963-1015`
- **Issue and Impact:** `run_child` passes `Config::read_from_path(config_path)` straight to `Node::launch(cfg)` without checking `cfg.rpc.unrestricted.address`. A hand-edited `cuprate.toml` with `0.0.0.0` or a LAN IP exposes unrestricted RPC to the network, contradicting `SECURITY.md` and ADR-0002. In addition, `set_setting_at` only guards `key == "rpc.unrestricted.address"`, so setting `rpc.unrestricted` to an inline TOML table `{ address = "0.0.0.0" }` bypasses the check.
- **Concrete Fix:** Reject or clamp non-loopback `cfg.rpc.unrestricted.address` in `run_child` before `Node::launch(cfg)`. In `set_setting_at`, inspect the resulting `doc`'s `rpc.unrestricted.address` after applying the edit before writing to disk.
- **Effort:** S

#### H2. Command and directive injection in generated OS service units, Windows `.cmd` files, and notification scripts
- **Severity:** High
- **Location:** `crates/xmrtui-core/src/watch.rs:78-87`, `watch.rs:326-352`, `watch.rs:464-499`, `crates/xmrtui-core/src/local.rs:899-905`, `local.rs:926-943`, `crates/xmrtui-core/src/os_unit.rs:138-145`
- **Issue and Impact:**
  1. `watch::windows_cmd_script` and `local::windows_cmd_script` interpolate `wallet_path`, `password_file`, `network`, `daemon_url`, `config`, and `exe` raw into `.cmd` files; metacharacters (`"`, `&`, `|`, `^`, `%`, `\r`, `\n`) execute arbitrary commands under `cmd.exe`.
  2. `os_unit::exec_arg` does not reject `\n` or `\r`, and `network` is interpolated unvalidated into `Description=`, `Environment=`, and `ExecStart=`, enabling systemd directive injection.
  3. `windows_toast_script` uses PowerShell single quotes (breakable via Unicode typographic quotes in PowerShell 5.1); macOS `osascript` uses Rust `Debug` escaping (`\u{...}` is invalid AppleScript); Linux `notify-send` omits `--` before `title`/`body`.
- **Concrete Fix:** Allowlist `network` (`mainnet`/`stagenet`/`testnet`), reject control characters in `exec_arg` and unit builders, reject `cmd.exe` metacharacters (or emit `schtasks` XML without `.cmd`), pass toast/notification strings via env vars (PowerShell), `on run argv` (`osascript`), and `--` (`notify-send`).
- **Effort:** M

#### H3. Embedded Cuprate node connects P2P over clearnet even in `tor only`
- **Severity:** High
- **Location:** `crates/xmrtui-core/src/local.rs:963-1015`
- **Issue and Impact:** Starting `/local` or `/service install` while `/tor only` is active launches `cuprated` with default `p2p.clear_net`, opening direct clearnet peer connections and DNS lookups without warning or failing closed.
- **Concrete Fix:** Check `crate::tor::mode()` in `launch` and `run_child`. In `Mode::Only`, disable clearnet P2P and route via Tor P2P when configured, or fail closed with an explicit explanation.
- **Effort:** M

#### H4. MCP daily spend cap has cross-process race conditions and relies on wallet history
- **Severity:** High
- **Location:** `crates/xmrtui-mcp/src/main.rs:1279`
- **Issue and Impact:** Spend caps are validated against wallet history under an in-process mutex before sync. Two separate `xmrtui-mcp` processes pointing at the same wallet can both pass `XMRTUI_DAILY_CAP` (and cooldown) before either send is recorded. Restart enforcement also depends on history completeness and successful wallet persistence.
- **Concrete Fix:** Introduce a wallet-scoped durable reservation ledger protected by an OS file lock, write reservations before broadcast, and reconcile against confirmed history afterward.
- **Effort:** L

#### H5. Unbounded upstream/network response reads allow OOM DoS across relay, core HTTP/Stratum, and vendored RPC
- **Severity:** High
- **Location:** `relay/src/lib.rs:264`, `crates/xmrtui-core/src/miner.rs:1065`, `miner.rs:1099`, `node_auth.rs:426`, `node_auth.rs:437`, `price.rs:547`, `local.rs:137`, `local.rs:480`, `swap.rs:989`, `swap.rs:1017`, `swap.rs:1562`, `vendor/monero-simple-request-rpc/src/lib.rs:134`
- **Issue and Impact:** `relay` calls `upstream.bytes()`, core HTTP helpers call `.text()`/`.bytes()`, Stratum calls `BufReader::read_line()`, and `monero-simple-request-rpc` imposes no response size cap. A malicious or compromised upstream, daemon, pool, or plain-HTTP MITM can exhaust process memory.
- **Concrete Fix:** Stream HTTP bodies with per-endpoint byte caps (for example 1 to 4 MiB for JSON/relay/ban lists, 16 MiB for daemon RPC) and cap Stratum line reads via `AsyncReadExt::take(64 * 1024)`.
- **Effort:** M

#### H6. `SwapRouter` clients bake Tor proxy configuration at construction time
- **Severity:** High
- **Location:** `crates/xmrtui-core/src/swap.rs:949-957`, `swap.rs:1249-1257`, `swap.rs:1545-1554`, `crates/xmrtui-mcp/src/main.rs:514`
- **Issue and Impact:** `CypherGoat` and `GhostSwap` build `reqwest::Client` once in `build()`. Callers holding a `SwapRouter` across a Tor mode switch (`off` to `on`/`only`), including `xmrtui-mcp`, continue sending swap traffic over clearnet.
- **Concrete Fix:** Resolve the `reqwest::Client` per request from a proxy-keyed cache (matching `price::http_client()`), failing closed on proxy build error.
- **Effort:** S

#### H7. `watch::install_timer` writes unstripped `daemon_url` into world-readable unit/script files
- **Severity:** High
- **Location:** `crates/xmrtui-core/src/watch.rs:549-650`
- **Issue and Impact:** `install_timer` writes `daemon_url` verbatim into systemd, launchd, and Windows `.cmd` files with default umask (`0644`) without calling `node_auth::adopt(daemon_url)`. Passing `http://user:pass@host:18081` persists daemon credentials in plaintext in a world-readable unit file. It also checks only `wallet_path.is_file()` without verifying watch-only status at install time.
- **Concrete Fix:** Strip and store credentials via `node_auth::adopt(daemon_url)` at the start of `install_timer` and set `0600` permissions on generated unit/script files.
- **Effort:** S

#### H8. Default swap relay never switches to Tor v3 `.onion` service
- **Severity:** High
- **Location:** `crates/xmrtui-core/src/swap.rs:129`, `swap.rs:135-153`, `swap.rs:335-346`
- **Issue and Impact:** ADR-0004 and `SECURITY.md` describe a Tor v3 onion relay (`xmrtui-swap`), but `RELAY_DEFAULT` is hardcoded solely to clearnet `https://swap.cypher-punks.com`. Only `coins.json` switches to `.onion` (`COINS_URL_ONION`); swap traffic in Tor mode still exits Tor over clearnet through Caddy.
- **Concrete Fix:** Add `RELAY_DEFAULT_ONION` and select it when `tor::mode() != Mode::Off` and `XMRTUI_RELAY` is unset, or update ADR-0004 and `SECURITY.md` if the onion endpoint is not yet active.
- **Effort:** S

#### H9. Seed input, derived keys, and UI password/backup buffers have incomplete zeroization
- **Severity:** High
- **Location:** `crates/xmrtui-core/src/wallet/keys.rs:199-222`, `crates/xmrtui-tui/src/tui/mod.rs:1474-1478`, `tui/mod.rs:1639`, `tui/mod.rs:2420`, `tui/mod.rs:2684-2691`, `tui/mod.rs:2835-2843`, `tui/mod.rs:3655`, `crates/xmrtui-tui/src/main.rs:1810`, `main.rs:4973`, `main.rs:7624`, `main.rs:7685`, `main.rs:7726`
- **Issue and Impact:**
  - `keys.rs` keeps normalized/lowercased seed copies and intermediate entropy in ordinary `String`/non-zeroizing buffers.
  - `u_password`, `u_passphrase`, `u_seed`, and `pending_backup` are plain `String`/`Option<String>`, and `submit_password_change` clones `Zeroizing<String>` into plain `(String, String)`.
  - `card.password.clear()` and `self.u_password.clear()` set `len = 0` without overwriting heap bytes; `Zeroizing<String>::drop` then zeroizes `0..len` (0 bytes).
  - `submit_seed` derives the 25-word mnemonic before verifying the file password, putting seed words on the stack even on wrong-password attempts.
  - `App::close` and `select_send_source` leave `s_password` unzeroized and `send_confirm`/`send_prebuilt` populated.
- **Concrete Fix:** Wrap all secret strings/buffers in `Zeroizing`, replace `.clear()` with `zeroize::Zeroize::zeroize(...)`, derive `mnemonic()` only after `check_password_path` succeeds, and scrub `s_password`/`send_confirm`/`send_prebuilt` in `App::close` and `select_send_source`.
- **Effort:** M

#### H10. Wallet file atomic save does not `fsync` the parent directory after rename
- **Severity:** High
- **Location:** `crates/xmrtui-core/src/wallet/mod.rs:4278-4281`
- **Issue and Impact:** The temporary wallet file is synced via `sync_all` before `rename`, but the parent directory is not synced afterward. A sudden power loss or kernel crash can drop the rename directory entry even after `save` returned `Ok(())`.
- **Concrete Fix:** Open and `sync_all()` the parent directory after `std::fs::rename` on Unix platforms, and document Windows durability semantics.
- **Effort:** S

#### H11. Wallet mutex is held across network RPCs during send quote, sweep quote, and broadcast
- **Severity:** High
- **Location:** `crates/xmrtui-tui/src/main.rs:6314-6440`, `main.rs:6531-6566`, `main.rs:6654-6667`
- **Issue and Impact:** `wallet.lock().await` is held across `draft_send_from`, `draft_sweep_from`, `draft_sweep_tx_from`, `send_draft`, and `build_and_send_from`, all of which issue daemon RPCs (decoy lookups, fee queries, broadcast). On slow or Tor nodes, this stalls UI view refreshes, scans, saves, rescans, and quit saves.
- **Concrete Fix:** Snapshot required inputs/keys/metadata under a brief lock, perform RPC work without holding the mutex, and re-lock only to mark inputs spent, append history, and save.
- **Effort:** L

#### H12. OSC 52 30-second clipboard clear races stdout, drops on exit/lock, and misses `tx_key`
- **Severity:** High
- **Location:** `crates/xmrtui-tui/src/main.rs:1592-1595`, `main.rs:1608-1611`, `main.rs:2416-2447`, `main.rs:7762-7770`, `main.rs:9583-9591`
- **Issue and Impact:** Background Tokio tasks call `copy_osc52("")`, writing raw escape sequences to `io::stdout()` concurrently with ratatui's `terminal.draw()`. Quitting or locking within 30s drops or ignores the timer, leaving seeds or spend keys on the clipboard. `copy_tx_proof` sets no timer, and overlapping copies lack a generation counter.
- **Concrete Fix:** Track `clipboard_clear_at: Option<Instant>` on `App` in the main event loop, emit `copy_osc52("")` synchronously between `draw()` calls, flush immediately on lock/close/exit, and arm it for `copy_tx_proof`.
- **Effort:** S

#### H13. Stealth mode leaks addresses, amounts, balances, and scannable swap QRs across 8 panes
- **Severity:** High
- **Location:** `crates/xmrtui-tui/src/tui/mod.rs:5938`, `:6417-6421`, `:7161-7164`, `:7209-7236`, `:7349-7380`, `:7629-7733`, `:7916-7928`, `:8447-8465`, `:8590-8700`, `:9430-9435`, `crates/xmrtui-tui/src/tui/pickers.rs:64`
- **Issue and Impact:** While stealth mode (`s`) masks hero balance and Receive address/QR, it leaves sensitive data unmasked in `draw_tx` (`h.label` with recipient address, `own_label`, `h.note`, `h.tx_key`), `draw_swap` (scannable deposit QR, amounts, payout address, fiat), `draw_send` (`unlocked`, `picked`, `total`, `SendConfirm` recipients/fees/change), `draw_account_picker` (balances), `draw_miner` (payout address), `draw_request` (`asks for` amount), `draw_outputs` (`o.label`, subaddress names), and `draw_debug` (session logs containing addresses/amounts).
- **Concrete Fix:** Route every balance, amount, address, note, and QR through stealth helpers (`self.xmr()`, `self.addr()`, `if !self.stealth`), redact debug log output when stealth is active, and add render tests per pane.
- **Effort:** M

#### H14. `scan_loop` generation and lock/close races overwrite new daemon state and save dropped wallets
- **Severity:** High
- **Location:** `crates/xmrtui-tui/src/main.rs:5257-5291`, `main.rs:5566-5865`, `main.rs:5891-5931`
- **Issue and Impact:** `release_wallet` drops `sh.wallet` without bumping `sh.gen`, stopping `miner_control`, or clearing transient fields (`paid`, `sent`, `send_error`, `resolved_openalias`). An in-flight `scan_loop` holding a cloned `Arc<Mutex<OpenWallet>>` can mutate and save a locked wallet or write notices onto the lock screen. `scan_loop` checks `sh.gen != gen` only at loop top, so `refresh_tip` and post-batch updates from an old daemon can overwrite a newly connected daemon with `Failed`. Sleeps do not `select!` on `stop.wait()` or generation changes.
- **Concrete Fix:** Bump `sh.gen` and trigger a per-generation cancellation token in `release_wallet` and `install_daemon`; re-check `sh.gen == gen` before every `Shared` update and wallet save; stop `miner_control` on lock/close; `select!` all sleeps on cancellation and `stop.wait()`.
- **Effort:** M

#### H15. Clean exit leaves `ctx.stop` unset and miner threads running; `Ctx` drop order risks hang
- **Severity:** High
- **Location:** `crates/xmrtui-tui/src/main.rs:429-439`, `main.rs:733-760`, `main.rs:3781-3799`, `main.rs:8858-8920`, `main.rs:9112`
- **Issue and Impact:** Normal quit (`q`, `/quit`, `^C`) never calls `ctx.stop.request()` and never stops `sh.miner_control`. In `Ctx`, `rt: Runtime` drops before `shared`/`sh.local`, blocking until all `spawn_blocking` threads (RandomX dataset init, miner threads, `systemctl`, Argon2) terminate. `run_pool_miner` also calls `h.join()` on a Tokio async worker thread and skips a `miner_gen` check after dataset build. `spawn_tor_poll` and `local_catch_up` never select on `stop.wait()`.
- **Concrete Fix:** Call `ctx.stop.request()`, stop `miner_control`, and drop `sh.local` before exiting `main()`; shut down `ctx.rt` with `shutdown_timeout(Duration::from_secs(2))`; move `h.join()` into `spawn_blocking` and re-check generation after dataset init; select `stop.wait()` in poll loops.
- **Effort:** M

#### H16. Explorer launch (`o`) bypasses `tor only`, mis-parses `$BROWSER`, and leaks zombie processes
- **Severity:** High
- **Location:** `crates/xmrtui-tui/src/main.rs:2370-2410`
- **Issue and Impact:** Pressing `o` on a transaction in `tor::Mode::Only` opens `https://xmrchain.net/tx/<hash>` in the clearnet system browser with no block or warning, leaking IP and txid. `$BROWSER` is split on whitespace (breaking paths with spaces and ignoring POSIX `:`-separated lists), and child processes are never reaped.
- **Concrete Fix:** Refuse (or explicitly gate) explorer launches in `tor::Mode::Only`, parse `$BROWSER` on `:` on Unix without shell expansion, and reap spawned children on a detached thread as `play_sample` does.
- **Effort:** S

#### H17. Node failover ignores `tor::Mode::Only`, wasting all 3 attempts on clearnet nodes
- **Severity:** High
- **Location:** `crates/xmrtui-tui/src/main.rs:5965-6075`
- **Issue and Impact:** `failover_candidates` filters out `.onion` nodes when Tor is off, but never filters out clearnet nodes when `tor::mode() == tor::Mode::Only`. `try_failover` tries only 3 candidates (`FAILOVER_ATTEMPTS`), exhausting all 3 against clearnet entries that `Session::connect_with_timeout` immediately rejects, so `.onion` candidates are never reached.
- **Concrete Fix:** Pass `tor::Mode` to `failover_candidates`, filter to `tor::is_onion(url)` when `mode == tor::Mode::Only`, and add a unit test in `failover_tests`.
- **Effort:** S

#### H18. Backtick (`` ` ``) steals password keystrokes inside `Focus::SPassword`
- **Severity:** High
- **Location:** `crates/xmrtui-tui/src/main.rs:2218-2222`
- **Issue and Impact:** The `` ` `` debug-drawer shortcut runs before `else if app.focus.is_some() { app.type_char(c); }`. A wallet whose password contains `` ` `` can be unlocked on the modal, but the user cannot type `` ` `` into `Focus::SPassword` on the Send confirmation screen, preventing sends.
- **Concrete Fix:** Move the `` ` `` check after `app.focus.is_some()` (require `idle(app)`), matching `footer_has_debug_hint`.
- **Effort:** S

---

### Medium

#### M1. Key-image export (`XMRKI001`) has no authenticated header or AAD
- **Severity:** Medium
- **Location:** `crates/xmrtui-core/src/wallet/key_images.rs:14`, `key_images.rs:119`, `key_images.rs:129`
- **Issue and Impact:** Format is `XMRKI001 || nonce || ciphertext` with no AAD binding the magic/version/wallet context; identity checks happen only after decryption and JSON parsing.
- **Concrete Fix:** Authenticate the fixed header (`XMRKI001 || nonce`) as ChaCha20-Poly1305 AAD and specify strict trailing-byte handling.
- **Effort:** S

#### M2. Contacts file rewrite is non-atomic with a permissive-mode TOCTOU window
- **Severity:** Medium
- **Location:** `crates/xmrtui-core/src/contacts.rs:158`, `contacts.rs:176`
- **Issue and Impact:** `save_all` uses `std::fs::write` before `set_permissions(0o600)`. A crash can truncate contacts, and creation momentarily uses the process umask.
- **Concrete Fix:** Write to a sibling `0600` temp file, `sync_all`, `rename`, and sync the parent directory.
- **Effort:** S

#### M3. `OpenWallet::account_balance` uses unchecked `u64::sum`
- **Severity:** Medium
- **Location:** `crates/xmrtui-core/src/wallet/mod.rs:950`
- **Issue and Impact:** Summing persisted output amounts with plain `sum()` panics in debug builds or wraps silently in release builds on corrupt authenticated wallet payloads.
- **Concrete Fix:** Use `try_fold` with `checked_add` (or explicit `saturating_add`) across all persisted amount sums.
- **Effort:** S

#### M4. OpenAlias treats DNSSEC verification as informational rather than a send gate
- **Severity:** Medium
- **Location:** `crates/xmrtui-core/src/openalias.rs:108-111`
- **Issue and Impact:** `resolve` returns parsed addresses even when the DoH response lacks `AD: true`, carrying only `dnssec_verified: false`. Callers can pay unverified DNS records unless they inspect and enforce the flag.
- **Concrete Fix:** Require `dnssec_verified == true` by default (failing closed on unsigned records) or require an explicit opt-in confirmation gate at every caller.
- **Effort:** S

#### M5. `session.rs` password-file loading leaves an unzeroized `String` buffer
- **Severity:** Medium
- **Location:** `crates/xmrtui-core/src/session.rs:67-71`
- **Issue and Impact:** `std::fs::read_to_string` allocates a plain `String` before copying into `Zeroizing<String>`; env-based `XMRTUI_PASSWORD` cannot be zeroized in OS environ.
- **Concrete Fix:** Read password-file bytes directly into `Zeroizing<Vec<u8>>` / `Zeroizing<String>` and keep documenting `XMRTUI_PASSWORD_FILE` as preferred.
- **Effort:** S

#### M6. Append-only wallet payload lacks an explicit internal schema version
- **Severity:** Medium
- **Location:** `crates/xmrtui-core/src/wallet/mod.rs:4112`, `wallet/mod.rs:4135`
- **Issue and Impact:** `XMRWAL02` versions the outer AEAD container, while the inner plaintext grows by 18 optional suffix sections treating early EOF as an older wallet. A partial/truncated write within an optional section can be indistinguishable from a valid older file.
- **Concrete Fix:** Add an explicit payload schema version integer for future extensions while keeping the current 18-section parser as the v0 migration path.
- **Effort:** M

#### M7. MCP `send` falls back to raw unparsed destination string when no allowlist is set
- **Severity:** Medium
- **Location:** `crates/xmrtui-mcp/src/main.rs:1243`
- **Issue and Impact:** Destination parse errors fall back to the trimmed raw string instead of failing immediately, deferring address validation past policy checks and weakening canonical comparison guarantees.
- **Concrete Fix:** Parse and validate the destination address up front via `MoneroAddress`, rejecting parse errors before policy checks and audit logging.
- **Effort:** S

#### M8. MCP audit log does not tighten existing file permissions and fails open on write errors
- **Severity:** Medium
- **Location:** `crates/xmrtui-mcp/src/main.rs:155-185`
- **Issue and Impact:** `OpenOptions::mode(0o600)` applies only on creation; a pre-existing `0644` audit file keeps its broad permissions (drifting from ADR-0003). Open/write errors are logged to stderr while `send` still proceeds.
- **Concrete Fix:** Call `set_permissions(0o600)` on existing audit files on Unix and decide/document whether audit write failures fail closed on `send`.
- **Effort:** S

#### M9. Relay trusts `X-Forwarded-For` while defaulting to `0.0.0.0:8099`
- **Severity:** Medium
- **Location:** `relay/src/lib.rs:44`, `relay/src/lib.rs:153`
- **Issue and Impact:** `client_ip` unconditionally trusts the first `X-Forwarded-For` value assuming a loopback reverse proxy, while `RELAY_BIND` defaults to `0.0.0.0:8099`. Direct callers can spoof `X-Forwarded-For` to bypass rate limits.
- **Concrete Fix:** Default `RELAY_BIND` to `127.0.0.1:8099` (or require explicit trusted-proxy CIDR/config before honoring `X-Forwarded-For`).
- **Effort:** S

#### M10. Vendored `cuprate-address-book` does not persist anchors or dynamic ban lists
- **Severity:** Medium
- **Location:** `vendor/cuprate-address-book/src/store.rs:10`
- **Issue and Impact:** Restarting the embedded Cuprate node loses dynamic peer bans and anchor peers (only static `ban_list.txt` entries are reloaded).
- **Concrete Fix:** Track upstream Cuprate persistence support or persist ban/anchor sets in a versioned store file with round-trip tests.
- **Effort:** M

#### M11. Secret zeroization gaps in `node_auth.rs`, `watch.rs`, and `swap.rs`
- **Severity:** Medium
- **Location:** `crates/xmrtui-core/src/node_auth.rs:95-100`, `:150-163`, `:193-204`, `:212-273`, `crates/xmrtui-core/src/watch.rs:143-148`, `:290-292`, `crates/xmrtui-core/src/swap.rs:901`, `:1226`
- **Issue and Impact:** Plaintext intermediate copies (`format!("{}:{}", ...)`, Base64 tokens, JSON `Store` map/text, `login_from_env` raw string, `watch` password `raw` and `[0u8; 32]` stack key) and public `CypherGoat::api_key` / `GhostSwap::secret` fields are not wrapped in `Zeroizing`.
- **Concrete Fix:** Wrap intermediate secret buffers and swap credential fields in `Zeroizing`, and zeroize stack arrays before returning.
- **Effort:** S

#### M12. File permission TOCTOU windows and world-readable defaults on Tor, watch, and swap files
- **Severity:** Medium
- **Location:** `crates/xmrtui-core/src/tor.rs:112-117`, `:378-395`, `:641-651`, `crates/xmrtui-core/src/swap.rs:805-816`, `crates/xmrtui-core/src/watch.rs:311-323`
- **Issue and Impact:** `~/.xmrtui/tor` and `~/.xmrtui/swaps` write before `chmod 0600` (TOCTOU window); `watch::write_secret_file` does not tighten existing `watch-<net>.pass` permissions; private Tor `DataDirectory` (`~/.local/share/xmrtui/tor`), `torrc`, `tor.log`, and `tor.pid` use default umask (`0755`/`0644`), which can make Tor refuse startup and exposes usage metadata.
- **Concrete Fix:** Create sensitive files atomically with `0600` (and enforce `0600` on existing files); enforce `0700` on Tor `DataDirectory` and `0600` on `torrc`, `tor.log`, and `tor.pid`.
- **Effort:** S

#### M13. Digest auth `cnonce` is predictable and `Mode::On` routes clearnet inconsistently
- **Severity:** Medium
- **Location:** `crates/xmrtui-core/src/node_auth.rs:109`, `:121-134`, `:467-472`, `crates/xmrtui-core/src/tor.rs:131-136`
- **Issue and Impact:** Digest `cnonce` uses a deterministic counter (`count.to_le_bytes()`) instead of cryptographic randomness. In `Mode::On`, `tor::dial` connects clearnet daemons directly, whereas `tor::proxy_url()` returns `Some(socks5h://...)`, routing `node_auth::verify` and `miner::fetch_template` to the same clearnet daemon through Tor (failing if Tor is down). Also `node_auth::host_port` does not split on `?`/`#`.
- **Concrete Fix:** Generate 16 random bytes from `OsRng` for `cnonce`; align `Mode::On` routing between `tor::dial` and reqwest callers (or document that `Mode::On` proxies all HTTP traffic via Tor); split on `['/', '?', '#']` in `node_auth::host_port`.
- **Effort:** S

#### M14. Tor daemon lifecycle flaws: un-bounded `systemctl`, leaked child on timeout, broken macOS `stop_local`
- **Severity:** Medium
- **Location:** `crates/xmrtui-core/src/tor.rs:288`, `:357-498`, `:596-668`
- **Issue and Impact:** `systemctl start tor` runs without a timeout or `--no-ask-password` (can hang on Polkit). On 15s startup timeout, `start_local` drops `child` without killing/reaping it and leaves `tor.pid`. `owns(pid)` relies on Linux `/proc/{pid}/cmdline`, so `stop_local` fails on macOS/FreeBSD and orphans `tor`. `--SocksPort <port>` binds IPv4 only even when `XMRTUI_TOR_SOCKS` is `[::1]:9050`. Loopback bridges cache by `host:port` alone, ignoring `XMRTUI_TOR_SOCKS` changes and staying alive after `/tor off`.
- **Concrete Fix:** Reuse bounded `os_unit::systemctl` (with `--no-ask-password`), kill/reap on timeout, add a macOS `ps` fallback in `owns()`, pass full `<socks>` to `--SocksPort`, and key/cancel loopback bridges by `(proxy, host:port)`.
- **Effort:** M

#### M15. `miner.rs` template bounds panic, `stride == 0` loop, unverified Stratum `submit`, 4 GiB dataset race, and Stratum dev-fee skip
- **Severity:** Medium
- **Location:** `crates/xmrtui-core/src/miner.rs:109-114`, `:532`, `:733-789`, `:820-833`, `:862`, `:963`, `:1106-1139`, `:1197`, `crates/xmrtui-tui/src/main.rs:9034-9168`
- **Issue and Impact:**
  1. `parse_template` does not validate `nonce_offset(&template_blob) + 4`, letting malformed replies panic in `blob_with_nonce`.
  2. `search_with_vm` does not guard `stride == 0` (infinite loop on one nonce).
  3. `DatasetCache::get` drops its mutex before building the 2 GiB dataset, allowing concurrent callers to allocate 4 GiB.
  4. `StratumClient::submit` returns `Ok(())` without reading the pool's JSON-RPC accept/reject reply (counting rejected shares as accepted); `spawn_pool_workers` hardcodes `blob[39..43]`; `decode_stratum_target` accepts all-zero targets.
  5. `run_pool_miner` increments `job_count` twice on the 100th job (`100 -> 101`), skipping mainnet dev-fee rounds unless a share is found on job 99.
- **Concrete Fix:** Validate `nonce_offset` bounds on both blobs and use `nonce_offset` in pool workers; clamp `stride.max(1)`; serialize dataset builds with a dedicated mutex; await/correlate Stratum submit responses by JSON-RPC `id`; reject zero targets; fix the `job_count` double increment.
- **Effort:** M

#### M16. `local.rs` Windows `home()` ignores `USERPROFILE`, `launch()` duplicates running nodes, and `Drop` hard-kills on Windows
- **Severity:** Medium
- **Location:** `crates/xmrtui-core/src/local.rs:38-42`, `:827-839`, `:913`, `:1062-1143`, `:1237-1273`
- **Issue and Impact:** `local::home()` reads only `HOME` (falling back to `.` on Windows). `launch()` spawns a duplicate `cuprated` even if the RPC port already answers. `terminate()` calls `child.kill()` immediately on Windows (risking Fjall DB corruption), and `Drop` relies on a detached thread that may not finish before process exit. `port_answers` fails on `http://localhost:18081`.
- **Concrete Fix:** Use `crate::home_dir()` everywhere, check `port_answers` before spawning, resolve `localhost` in `port_answers`, and provide an explicit `async fn shutdown(self)` called before exit.
- **Effort:** M

#### M17. `swap.rs` `.max()` error-field bug, `wei()` `f64` precision loss, and unsanitized HTTP error bodies
- **Severity:** Medium
- **Location:** `crates/xmrtui-core/src/swap.rs:277-282`, `swap.rs:1034`, `swap.rs:1153-1156`
- **Issue and Impact:** `str_field(&v, "message").max(str_field(&v, "error"))` compares lexicographically instead of falling back on empty string. `wei(amount)` computes `amount * 1e18` in `f64`, losing exact wei precision above ~`0.009 ETH` in EIP-681 QR URIs. Non-JSON HTTP error bodies are returned verbatim without truncation or control-char stripping.
- **Concrete Fix:** Fall back on empty `message`, scale decimal strings with integer arithmetic for `wei()`, and truncate/strip control chars from error bodies.
- **Effort:** S

#### M18. UTF-8 byte-slice panic in `host_text` and corrupted stealth chunks in `as_bytes().chunks(w)`
- **Severity:** Medium
- **Location:** `crates/xmrtui-tui/src/tui/mod.rs:1000-1006`, `:6452`, `:7219`, `:8078`, `:8704`
- **Issue and Impact:** `host_text` slices `&host[..8]` and `&host[host.len() - 24..]` by bytes, panicking on non-ASCII hostnames > 40 bytes. Four panes chunk `addr.as_bytes().chunks(w)`, splitting 3-byte `'•'` glyphs in stealth mode on widths not divisible by 3 and rendering replacement characters.
- **Concrete Fix:** Slice by `chars()` in `host_text` and chunk `addr.chars().collect::<Vec<_>>().chunks(w)` (matching `draw_address_card` at `tui/mod.rs:5687`).
- **Effort:** S

#### M19. Six bare `.unwrap()` calls on `Mutex::lock()` and panic hook missing `DisableMouseCapture`
- **Severity:** Medium
- **Location:** `crates/xmrtui-tui/src/main.rs:565`, `:4715`, `:5750`, `:6331`, `:6523`, `:6842`, `:6869`
- **Issue and Impact:** Six sites use `.lock().unwrap()` instead of `.unwrap_or_else(|e| e.into_inner())`, cascading any worker panic into a TUI crash. On panic, the panic hook omits `DisableMouseCapture`, leaving SGR mouse sequences dumping into the user's shell.
- **Concrete Fix:** Add a shared `lock_shared()` helper using `.into_inner()` and include `DisableMouseCapture` in the panic hook.
- **Effort:** S

#### M20. Multi-account unlocked balance and receive address bugs
- **Severity:** Medium
- **Location:** `crates/xmrtui-tui/src/main.rs:1009-1026`
- **Issue and Impact:** When `active_account != 0`, `app.view.balance` uses `w.account_balance(acct)` while `app.view.unlocked` uses wallet-wide `w.unlocked_balance(tip)` instead of `w.account_unlocked(acct, tip)`, causing `unlocked > balance`. `receive_addresses` also hardcodes account `0`.
- **Concrete Fix:** Use `w.account_unlocked(acct, tip)` for non-zero accounts and scope `receive_addresses` to `active_account`.
- **Effort:** S

#### M21. Synchronous Argon2 checks block TUI loop; unbounded connect RPCs; predictable `/tmp` audio files
- **Severity:** Medium
- **Location:** `crates/xmrtui-tui/src/main.rs:1282-1288`, `:5192`, `:5493`, `:6629`, `:7634`, `:7947`, `:8876-8883`, `:9507-9510`
- **Issue and Impact:** Argon2 password verification runs synchronously on the UI thread (freezing slow CPUs/Termux and bouncing `send_broadcast` during scans). `connect_daemon`/`local_catch_up` lack `tokio::time::timeout(TIP_WAIT, ...)`. `play_sample` writes to predictable `/tmp/xmrtui-*` paths vulnerable to local symlink races on multi-user systems.
- **Concrete Fix:** Offload password checks to `spawn_blocking`, wrap connect/tip RPCs in `TIP_WAIT`, and cache audio files in `~/.xmrtui/cache/` (`0700`).
- **Effort:** M

#### M22. TUI UX/state defects: miner address mismatch, unconditional OpenAlias overwrite, broken `/fiat` sort click, modal precedence mismatch
- **Severity:** Medium
- **Location:** `crates/xmrtui-tui/src/tui/mod.rs:1691-1740`, `:2784-2843`, `:3521-3524`, `:4570-4608`, `:9430-9435`, `crates/xmrtui-tui/src/main.rs:956-959`, `:1807-1906`, `:2336`, `:2361`, `:4790`, `:6191-6234`, `:8910-8919`
- **Issue and Impact:**
  - `draw_miner` displays `shown_address()` (Receive subaddress) while `miner_toggle` mines to `view.address` (primary), and pool mining needlessly rejects empty `daemon_url`.
  - Async OpenAlias resolution overwrites `app.s_addr` unconditionally even if the user switched panes, edited the field, or used batch send.
  - Clicking `Hit::FiatSort` toggles sort twice (`App::click` and `sort_fiat`), turning the click into a no-op.
  - `draw()` and `handle_key()` check the 19 separate `Option<...>` overlay fields in different orders, and right-click `app.close()` fails to dismiss pickers.
- **Concrete Fix:** Show `self.view.address` in `draw_miner` and gate `daemon_url` check on solo mode; carry original alias + row index in `resolved_openalias`; remove duplicate toggle in `App::click`; replace the 19 overlay fields with one `active_modal: Option<Modal>` enum.
- **Effort:** M

---

### Low

- **L1. Unchecked `account + 1` addition (`crates/xmrtui-core/src/wallet/mod.rs:890`):** `u32::MAX` panics in debug or wraps in release. Use `checked_add`. (Effort: S)
- **L2. Swallowed restore-index write errors (`crates/xmrtui-core/src/wallet/mod.rs:211`, `:331`):** Best-effort writes hide failures from diagnostics. Surface via debug log/status. (Effort: S)
- **L3. Invariant `unwrap`/`expect` calls in `keys.rs` (`crates/xmrtui-core/src/wallet/keys.rs:135`, `:147`, `:262`):** Propagate `Result` where callers already return `Result`. (Effort: S)
- **L4. Relay rate-limit bucket pruning threshold (`relay/src/lib.rs:140`):** Expired entries are only pruned when map length exceeds 4096. Add periodic pruning or bounded eviction. (Effort: S)
- **L5. `install.sh` assumes `$HOME` under `set -u` (`install.sh:19`):** Fails without a clear diagnostic in stripped environments when `XMRTUI_INSTALL_DIR` is unset. Guard `${HOME:-}` explicitly. (Effort: S)
- **L6. `tor::proxy_builder` drops caller timeouts on fallback (`crates/xmrtui-core/src/tor.rs:166-171`) and `swap_http_client` panics via `.expect()` (`swap.rs:975-977`, `:1545-1554`):** Preserve timeouts on fallback, call `preflight()` in `CypherGoat::assets()`, and return `Result` from `swap_http_client`. (Effort: S)
- **L7. `price::money` misformats negative numbers (`"-,100.00"`) and `parse_amount` omits `per_xmr` finite/positive check (`crates/xmrtui-core/src/price.rs:152-157`, `:251-263`):** Handle sign before comma grouping and mirror `parse_coin_amount`'s guard. (Effort: S)
- **L8. `nodes::resolve` matches `""` to localhost and substring-matches custom URLs (`crates/xmrtui-core/src/nodes.rs:173-187`):** Check `q.contains("://")` before curated substring matching and reject empty input. (Effort: S)
- **L9. Non-atomic in-place writes for `node-auth`, `cuprate.toml`, `ban_list.txt`, `swaps`, `price-cache` (`node_auth.rs:221`, `local.rs:145`, `:369`, `swap.rs:805`, `price.rs:729`):** Use sibling temp file + `sync_all` + `rename`. (Effort: S)
- **L10. TUI cursor overflow, inconsistent `HOME` lookups, and minor picker glitches (`tui/mod.rs:5063-5091`, `:8999`, `:10224`, `tui/pickers.rs:621`, `:724-728`, `main.rs:4315`, `:4373`, `:6951`, `:6969`):** Clamp scrolled cursor X without adding `skip`, switch TUI path helpers to `xmrtui_core::home_dir()`, guard empty fiat picker `1/0`, clip contact names, pass `choices` to node scrollbar, and include `delete_account_card`/`wallet_file_card` in `footer_has_debug_hint`. (Effort: S)
- **L11. Parallel-test race on global `theme::palette()` (`crates/xmrtui-tui/src/render_tests.rs:5768-5812`):** `seed_card_renders_colored_numbered_pills_and_checksum` draws with the process-global theme at line 5780, then reads `theme::palette()` again at line 5793 while sibling theme tests mutate the global palette concurrently. Fails intermittently under default parallel `cargo test` and passes reliably with `--test-threads=1`. Serialize tests that mutate global theme/language state with a test mutex or pass an explicit palette. (Effort: S)

---

### Architectural Debt

#### A1. Business and blockchain orchestration logic leaked into `xmrtui-tui`
- **Location:** `crates/xmrtui-tui/Cargo.toml:19-21`, `crates/xmrtui-tui/src/main.rs:5461-6695`, `main.rs:8927-9480`
- **Issue and Impact:** `README.md` and `docs/wallet.md` state that `xmrtui-tui` owns zero wallet logic, yet `xmrtui-tui` directly depends on `monero-address`, `monero-wallet`, and `monero-simple-request-rpc` and implements `scan_loop`, `tip_heartbeat`, failover ranking/dialing, send/sweep UTXO pre-checks, solo/pool mining loops (including 1% mainnet dev-fee scheduling), and config persistence.
- **Concrete Fix:** Extract a UI-agnostic `SyncRunner`/`WalletController` and `MinerController` into `xmrtui-core`, removing direct `monero-simple-request-rpc` and `monero-wallet` trait imports from `xmrtui-tui`.
- **Effort:** L

#### A2. Monolithic source files (`wallet/mod.rs` 7.5k LoC, `tui/main.rs` 9.9k LoC, `tui/mod.rs` 10.8k LoC)
- **Location:** `crates/xmrtui-core/src/wallet/mod.rs`, `crates/xmrtui-tui/src/main.rs`, `crates/xmrtui-tui/src/tui/mod.rs`
- **Issue and Impact:** Combining persistence, scanning, transaction construction, UI rendering, modal state, and async workers inside three 7k to 11k LoC files caused C2, H13, H14, H18, and M22.
- **Concrete Decomposition Plans:**
  - `crates/xmrtui-core/src/wallet/`: split `mod.rs` into `store.rs` (container, AAD, atomic save, payload codec), `scan.rs` (fast-window, backfill, batch fetch), `ledger.rs` (outputs, history, balances, subaddresses), `send.rs` (drafting, sweeps, coin selection, broadcast), `restore.rs` (restore index, date/txid height resolution), `fees.rs` (fee levels, `SpendCaps`), and `export.rs` (CSV).
  - `crates/xmrtui-tui/src/main.rs`: split into `main.rs` (CLI, hardening, event loop, clean shutdown), `state.rs` (`Shared`, `WalletIdentity`, `Ctx`, `Stop`, `refresh_view`), `input.rs` (key/mouse routing), `commands.rs` (slash-command handlers), `prefs.rs` (file prefs via `xmrtui_core::home_dir`), `platform.rs` (OSC52, explorer, audio, notifications, crash log), and `workers/{sync,send,swap,local,miner}.rs`.
  - `crates/xmrtui-tui/src/tui/mod.rs`: split into `tui/mod.rs` (`App` with single `Modal` enum), `tui/view.rs` (`WalletView`, sorting, filtering, fingerprints), `tui/form.rs` (forms, cards, QR, scrollbar), `tui/chrome.rs` (title, tabs, palette, footer), `tui/panes/{welcome,balance,send,receive,swap,outputs,node,local,miner,debug}.rs`, and `tui/modals.rs`.
- **Effort:** L

#### A3. Five duplicated `home_dir()` helpers and three duplicated URL/loopback parsers in `xmrtui-core`
- **Location:** `crates/xmrtui-core/src/lib.rs:69`, `local.rs:38`, `local.rs:342`, `local.rs:827`, `watch.rs:254`, `os_unit.rs:156`, `node_auth.rs:121`, `tor.rs:260`, `tor.rs:692`
- **Issue and Impact:** Four local `home_dir` copies fall back silently to `.` (contradicting `lib.rs:74`), and divergent URL/loopback parsers directly caused C5.
- **Concrete Fix:** Consolidate on `crate::home_dir()` and one shared tested `net_util` host/port/loopback parser.
- **Effort:** S

#### A4. Unused `CommandRunner` seam in `os_unit.rs` and missing timeouts on `launchctl`/`schtasks`
- **Location:** `crates/xmrtui-core/src/os_unit.rs:24-48`, `os_unit.rs:65`
- **Issue and Impact:** `systemctl()` bypasses `CommandRunner`, while `launchctl` and `schtasks` lack the 10s deadline that `systemctl` enforces.
- **Concrete Fix:** Route all three OS CLIs through one timeout-bounded runner and either inject `CommandRunner` in tests or remove the unused trait.
- **Effort:** S

#### A5. Vendored `monero-daemon-rpc` skips RPC version discovery
- **Location:** `vendor/monero-daemon-rpc/src/lib.rs:145`
- **Issue and Impact:** Leaves version-dependent RPC handling implicit across `monerod` and `cuprated` upgrades.
- **Concrete Fix:** Add explicit version discovery when upstream behavior diverges further, and keep tracking the three minimal patches in `vendor/`.
- **Effort:** M

---

## Vendored Crates, CI, and Supply-Chain Review

### Vendored Patches (`vendor/`)
1. `vendor/monero-simple-request-rpc`: Patches `MoneroDaemon::new` batch probe for Cuprate's plain-text 400 and adds `Content-Type: application/json` on JSON routes (Cuprate 415). Risk: unbounded response body buffering (H5).
2. `vendor/monero-daemon-rpc`: Fixes `get_outs.bin` (`amount`) and `get_output_distribution.bin` (`amounts`) epee encoding from `u8` to `u64` for Cuprate's strict epee parser. Risk: no RPC version discovery (A5).
3. `vendor/cuprate-address-book`: Adds static `monerod`-format `ban_list.txt` loading (`CUPRATE_BAN_LIST` / `<peer_store_dir>/ban_list.txt`). Risk: anchors and dynamic bans are not persisted across restarts (M10).

### CI & Supply Chain (`.github/workflows/`, `.cargo/audit.toml`, `deny.toml`, `relay/Dockerfile`)
- Workflow actions are pinned to full commit SHAs with scoped job permissions and empty top-level permissions.
- `release.yml` produces SHA-256 checksums and GitHub build-provenance attestations; `relay.yml` signs GHCR images keylessly with cosign and attaches SLSA provenance and SPDX SBOMs.
- `relay/Dockerfile` uses digest-pinned Rust/Debian base images and a non-root runtime UID.
- `.cargo/audit.toml` ignores 5 upstream-blocked RustSec advisories (`RUSTSEC-2026-0387`, `RUSTSEC-2026-0620`, `RUSTSEC-2026-0459`, `RUSTSEC-2023-0071`, `RUSTSEC-2022-0004`), each traced to `cuprated`, `monero-oxide`, or `arti`.

---

## Test Coverage Gaps

Current offline test count: **450 passing tests** (195 `xmrtui-core`, 11 `xmrtui-mcp`, 235 `xmrtui-tui`, 9 `xmrtui-relay`). Priority missing tests:

1. **Solo coinbase spendability:** Round-trip test proving a `build_template_local` coinbase scans and validates as spendable under `xmrtui-core::wallet` (would have caught C1).
2. **Lock/close overlay scrubbing:** `render_tests.rs` test locking with `keys_card`, `delete_account_card`, and `account_picker` open (would have caught C2).
3. **Stealth completeness matrix:** Render tests asserting stealth redaction across `draw_tx`, `draw_send`, `draw_swap`, `draw_outputs`, `draw_account_picker`, `draw_miner`, `draw_request`, and `draw_debug` (H13).
4. **Resize fuzz parity:** Add `Pane::Miner`, `keys_card`, `account_picker`, `lang_picker`, `delete_account_card`, `wallet_file_card`, `node_opts`, `contact_add`, and split `debug_drawer` to `every_pane_and_card_draws_at_every_size` (`render_tests.rs:6240-6497`), and add `Pane::Outputs` and `Pane::Miner` to `every_palette_paints_every_glyph`.
5. **Tor fail-closed tests:** Tests for `tor::is_loopback("127.attacker.com") == false` (C5), `StratumClient::connect` refusing clearnet in `Mode::Only` (C4), `SwapRouter` honoring runtime Tor mode switches (H6), and `failover_candidates` in `Mode::Only` (H17).
6. **Input and edge-case tests:** Backtick inside `Focus::SPassword` (H18), `Hit::FiatSort` click (M22), non-ASCII `host_text` and narrow stealth chunks (M18), and concurrent MCP send-cap isolation (H4).

---

## Rustdoc Audit

### Compiler Warnings (`cargo doc --workspace --no-deps`)
1. `crates/xmrtui-core/src/wallet/mod.rs:2975`: `SpendCaps` links to private item `check_payments` (`rustdoc::private_intra_doc_links`).
2. `crates/xmrtui-core/src/local.rs:53`: `config_path` links to private item `run_child` (`rustdoc::private_intra_doc_links`).
3. `crates/xmrtui-tui/src/tui/mod.rs:1442`: unclosed HTML tag `<currency>` (`rustdoc::invalid_html_tags`).

### Misleading or Misattached Doc Comments
- `crates/xmrtui-core/src/swap.rs:11-13`, `:185-200`: Still claim `./.env` is read and overrides env vars, contradicting the no-op body at `:205`.
- `crates/xmrtui-core/src/swap.rs:633-642`: `SavedOrder` doc comment is attached to `MAX_SAVED_ORDERS` instead of `pub struct SavedOrder`.
- `crates/xmrtui-core/src/miner.rs:836-847`: `dataset_for` doc comment is stacked above `full_mem_flags()`, leaving `dataset_for` undocumented.
- `crates/xmrtui-core/src/tor.rs:14`: Claims `on` leaves clearnet direct, whereas `proxy_url()` routes all reqwest HTTP calls through Tor in `Mode::On`.
- `crates/xmrtui-core/src/watch.rs:3-4` and `local.rs:14-17`: Module docs mention only systemd/cron, omitting macOS `launchd` and Windows Task Scheduler.
- `crates/xmrtui-core/src/price.rs:582`: Says quotes are cached in-process for a minute, whereas `CACHE_TTL` is `POLL_SECS` (5 minutes, `price.rs:23,28`).

### Missing `///` Docs on Public API Items (`xmrtui-core`)
- `wallet/mod.rs`: `HistoryEntry`, `StoredOutput`, and several `OpenWallet` methods/fields (`:483`, `:724`).
- `wallet/keys.rs`: `Keys` fields (`:8`).
- `wallet/key_images.rs`: `KeyImageRecord`, `KeyImageImport` (`:22`).
- `contacts.rs`: `Contact` fields (`:26`).
- `openalias.rs`: `OpenAliasRecord` fields (`:10`).
- `swap.rs`: `api_key`, `Quote`, `Rate`, `TradeStatus` (`label`, `done`), `Trade`, `SavedOrder` (`from_trade`), `CypherGoat`.
- `local.rs`: `service_name`, `service_unit_path`, `service_state`, `launchd_label`, `launchd_plist_path`, `windows_task_name`, `windows_cmd_path`, `LocalNode`.
- `miner.rs`: `Control::{new,stop,stopped}`, `DatasetCache::new`, `dataset_for`.
- `price.rs`: `Price`.
- `tor.rs`: `Mode` (`name`, `parse`), `path`, `Bootstrap::done`.
- `watch.rs`: `TimerState::label`, `service_name`, `timer_name`, `service_unit_path`, `timer_unit_path`, `launchd_label`, `launchd_plist_path`, `windows_task_name`, `windows_cmd_path`.
- `node_auth.rs`: `Credentials::{user,pass,host}`, `Endpoint::has_login`.
- `nodes.rs`: `Remote`, `Remote::url`.
