# ADR-0001: Wallet File Encryption (`XMRWAL02`) & Memory Hardening

- **Status:** Accepted
- **Date:** 2026-12-22

## Context
`xmrtui` stores each wallet as a single file (`~/.xmrtui/wallets/<name>.xmrw`). We evaluated supporting `monero-wallet-cli`'s `.keys` + Boost binary cache format vs. maintaining our own container, and hardening at-rest and in-memory key protection.

## Decision
1. **Keep `.xmrw` (`XMRWAL02`), do not implement `.keys` / Boost parsing.**
   - `monero-wallet-cli` uses unauthenticated ChaCha8 + Keccak-256 and C++ Boost serialization across two files.
   - `.xmrw` uses **Argon2id (64 MiB RAM, 3 passes, 1 lane)** + **ChaCha20-Poly1305** in a single atomically written (`0600`, `sync_all`, rename) file.
   - Universal portability across Monero wallets (Cake, Feather, `monero-wallet-cli`) is provided by the **25-word mnemonic seed**, not by sharing proprietary cache files.
2. **Self-describing authenticated header (`XMRWAL02`, 48 bytes):**
   - `MAGIC ("XMRWAL02", 8B) || m_cost (u32 LE) || t_cost (u32 LE) || p_cost (u32 LE) || salt (16B) || nonce (12B)`.
   - The entire 48-byte header is passed as ChaCha20-Poly1305 Associated Data (AAD) so any header tampering or KDF downgrade fails authentication.
   - Opening a file with unexpected trailing bytes fails loudly so older binaries cannot silently strip newer metadata on save.
3. **OS-level process & memory hardening (`xmrtui_core::harden_process`):**
   - Disable core dumps (`RLIMIT_CORE=0` on Unix; `SetErrorMode(SEM_NOGPFAULTERRORBOX)` on Windows).
   - Block non-root debugger attach (`PR_SET_DUMPABLE=0` on Linux/Android; `PT_DENY_ATTACH` on macOS release builds).
   - Best-effort `mlock`/`VirtualLock` on derived key buffers alongside `zeroize` on drop.

## Consequences
- Stronger at-rest and runtime key protection than legacy Monero wallet files, with zero C++ Boost parser attack surface.
- Local metadata (notes, subaddress labels, frozen coins, `tx_keys`) is xmrtui-specific; funds remain 100% portable via 25-word seed.
