# ADR-0005: Workspace Split and Headless `Session`

- **Status:** Accepted
- **Date:** 2026-12-23

## Context

`xmrtui` ships both an interactive terminal wallet (`xmrtui`) and a headless stdio MCP server (`xmrtui-mcp`), plus a one-shot background watch-only sync mode (`xmrtui --watch-sync`). Duplicating wallet, scanning, fee, or spend-cap rules across front ends would cause balance and policy divergence.

## Decision

1. **Three-crate Cargo workspace (`xmrtui-core`, `xmrtui-tui`, `xmrtui-mcp`):**
   - `xmrtui-core` owns all wallet cryptography, storage, scanning, transaction construction, daemon transport, swaps, pricing, Tor, local node control, watch-only sync, and mining. It carries zero UI dependencies.
   - `xmrtui-tui` is the default workspace member (`cargo run`) and owns terminal rendering, key/mouse routing, and slash commands.
   - `xmrtui-mcp` is an explicit member (`cargo run -p xmrtui-mcp`) exposing the core over stdio MCP JSON-RPC.
2. **Shared headless `Session` (`xmrtui_core::session::Session`):**
   - Provides one non-interactive lifecycle (`open -> connect -> sync -> act`) driven by environment variables (`XMRTUI_WALLET`, `XMRTUI_PASSWORD_FILE`, `XMRTUI_DAEMON`, `XMRTUI_NETWORK`).
   - Reused by both `xmrtui-mcp` and `watch::run_once`.
3. **Standalone `relay/` workspace:**
   - Kept out of the root workspace (`exclude = ["relay"]`) so building the relay container image never pulls in `cuprated` or client crates.

## Consequences

- Both front ends share one source of truth for keys, balances, fees, and `SpendCaps`.
- Current debt: some TUI worker orchestration (`scan_loop`, failover, mining loops) still lives in `crates/xmrtui-tui/src/main.rs` and should migrate into `xmrtui-core` (tracked in `docs/review-report.md` A1).
