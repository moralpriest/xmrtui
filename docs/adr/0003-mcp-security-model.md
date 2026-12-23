# ADR-0003: MCP Agent Send-Path Security Model

- **Status:** Accepted
- **Date:** 2026-12-22

## Context
`xmrtui-mcp` exposes wallet operations to AI agents over stdio, where no human is watching a confirmation screen.

## Decision
1. **Fail-closed defaults:** Reads require `XMRTUI_MCP_READS=1`; sends are refused unless spend caps (`XMRTUI_MAX_SEND` / `XMRTUI_DAILY_CAP`) or `XMRTUI_ALLOW_UNCAPPED_SEND=1` are explicitly configured.
2. **Fee-inclusive rolling daily cap:** Rolling 24h spend accounting includes both sent amounts and transaction fees.
3. **Canonicalized allowlist:** Both configured allowlist entries (`XMRTUI_ALLOWLIST` / `XMRTUI_ALLOWLIST_FILE`) and destination addresses are parsed and canonicalized via `MoneroAddress` before comparison; misconfiguration refuses sends loudly.
4. **Hardened audit log:** `XMRTUI_AUDIT_LOG` is opened with `0600` permissions on Unix and surfaces open/write failures on `stderr` (never `stdout`, which carries MCP JSON-RPC).

## Consequences
- Agent misconfiguration fails closed rather than silently permitting spends.
