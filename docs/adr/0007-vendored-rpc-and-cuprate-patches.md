# ADR-0007: Minimal Vendored Patches for Cuprate Interoperability

- **Status:** Accepted
- **Date:** 2026-12-23

## Context

Connecting `monero-wallet` to the embedded `cuprated` 0.1.0-preview node exposed three upstream incompatibilities that broke connection setup, decoy selection, and static spy-node peer banning.

## Decision

Keep three minimal vendored forks under `vendor/`, excluded from the workspace and applied via Cargo `[patch]` entries in root `Cargo.toml`:

1. **`vendor/monero-simple-request-rpc`:**
   - Treats Cuprate's plain-text HTTP 400 on `/json_rpc` batch probes as "batches unsupported" instead of unreachable.
   - Sends `Content-Type: application/json` on JSON routes (Cuprate returns HTTP 415 without it).
2. **`vendor/monero-daemon-rpc`:**
   - Encodes `get_outs.bin`'s `amount` and `get_output_distribution.bin`'s `amounts` as epee `u64` instead of `u8` (Cuprate's strict epee parser rejects `u8` with HTTP 500).
3. **`vendor/cuprate-address-book`:**
   - Loads `monerod`-format static IP/CIDR ban lists (`CUPRATE_BAN_LIST` or `<peer_store_dir>/ban_list.txt`) so the embedded node honors the MRL spy-node ban list.

## Consequences

- Local Cuprate syncing, decoy lookups, and static peer banning work out of the box without waiting for upstream releases.
- Each vendored crate must be tracked and removed once upstream releases incorporate the fix; security gaps in vendored copies (such as unbounded response reads in `monero-simple-request-rpc`) must be tracked alongside workspace code.
