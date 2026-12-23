# ADR-0006: Two-Phase Fast-Window and Backfill Scanning

- **Status:** Accepted
- **Date:** 2026-12-23

## Context

Restoring a Monero wallet from an old height or genesis over a remote RPC daemon takes hours to days. Users opening a wallet want recent payments visible within minutes without risking spending from an incomplete output set.

## Decision

1. **Fast window first (`FAST_WINDOW = 5_000` blocks):**
   - On connect, scanning prioritizes the newest 5,000 blocks near the chain tip using parallel block fetchers (`FETCH_LANES = 16`, `FETCH_CHUNK = 250`).
   - Once the fast window reaches the tip, recent activity and balances appear immediately while older history backfills behind `fast_lo`.
2. **Provisional balance safety guard (`partial: true`):**
   - While a backfill gap (`restore_height .. fast_lo`) remains open, balances are flagged provisional (`partial: true`) in both TUI and MCP.
   - All sends and sweeps are refused until the gap closes so an unscanned spend or historical output cannot corrupt input selection.
3. **Deduplicating ingest and restore index:**
   - Block ingestion deduplicates outputs by key image and one-time key so rescans (`/rescan <height|date>`) and overlapping windows preserve notes, freezes, and balances.
   - `~/.xmrtui/restore-index` caches earliest receive height per wallet fingerprint to skip empty history on future restores on the same machine.

## Consequences

- Restores show recent balances in minutes instead of waiting for full-chain replay.
- Spending remains blocked until backfill finishes, trading immediate spendability on cold restores for ledger accuracy.
