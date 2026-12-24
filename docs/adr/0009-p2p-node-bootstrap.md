# ADR-0009: P2P Node Bootstrap via `iroh-blobs`

- **Status:** Accepted
- **Date:** 2026-12-23

## Context
Syncing the embedded Cuprate mainnet node from genesis takes days and ~221 GB of disk space (`fjall/` index + `tapes/` flat files). Users who already have a synced node want to copy it directly to another machine or a trusted friend over LAN or the internet without cloud storage or external tools.

Empirical measurements on a synced mainnet Cuprate database showed that ~76% of the data (~168 GB of `prunable*` ring signatures and proofs) is incompressible cryptographic entropy (100% of original size under `zstd -1`), and full-chain compression saves only ~4-5% while burning hours of CPU. Transfer speed and reliability therefore depend on link saturation, NAT traversal, and chunk-level resume rather than compression.

## Decision
1. **Pure-Rust QUIC transport (`iroh-blobs`):** Embed `iroh` + `iroh-blobs` in `xmrtui-core` for direct UDP/QUIC P2P transfers with automatic LAN discovery, internet UDP hole-punching, encrypted relay fallback, and incremental BLAKE3 chunk verification with native resume.
2. **Ticket + QR pairing:** Share transfers via a self-contained cryptographic **Bootstrap ticket** (plus terminal QR code), requiring zero additional server infrastructure.
3. **Mainnet only & compatibility manifest:** Restrict node bootstrap to `mainnet` and bundle a small `manifest.json` (`format_version`, `network`, `height`, `cuprated_version`, `total_bytes`) validated before downloading.
4. **Automatic local-node pause & restart:** Because Cuprate holds a write lock on `fjall/` and `tapes/`, `xmrtui` automatically stops its managed local node (child process or OS service) before sending or swapping in a received chain, and restarts it afterward.
5. **Staged download & atomic swap:** Receivers download into `~/.xmrtui/cuprate/.incoming-mainnet/` so interrupted transfers resume cleanly without touching any existing chain, swapping into place only after 100% BLAKE3 verification (with an optional `--replace` flag when disk space is tight).
6. **Clearnet warning & trust boundary:** QUIC/UDP cannot traverse Tor; node bootstrap is permitted even in `tor only` mode after an explicit clearnet-bypass warning and confirmation, alongside a trust warning noting that raw database import skips consensus verification from genesis.

## Consequences
- Users can bootstrap a synced mainnet node over LAN or internet with zero external binaries and full resume support.
- `xmrtui-core` gains `iroh` and `iroh-blobs` dependencies (pure Rust, MIT/Apache-2.0).
- Recipients explicitly accept the trust-the-sender and clearnet-UDP tradeoffs before any bytes are transferred.
