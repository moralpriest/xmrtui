# Swap Rate Mode (Floating / Fixed) & Encrypted Swap History

## Intent & Why
Users need to choose between floating and fixed swap rates on CypherGoat, and view/refresh their swap history in the TUI without compromising security or privacy (no plaintext swap history left on disk).

## Goals
- Add `RateMode` (`Floating` | `Fixed`, default `Floating`) to swap quoting, creation, and saved order metadata.
- Pass `fixed=true` / `fixed=false` to CypherGoat `/estimate` and `/swap` (works transparently through the zero-log relay).
- Store swap history inside the encrypted `.xmrw` (`XMRWAL02`) wallet file as a new optional trailing section, scoped per wallet.
- Keep stored history minimal: order ID, rail, rate mode, pair, amounts, status, and timestamp. Never persist deposit or payout addresses.
- Migrate any legacy plaintext `~/.xmrtui/swaps` orders into the opened wallet on first load (when `swap-save` is enabled) and remove the plaintext file.
- Add a Floating / Fixed rate toggle and a Swap History view/modal to the TUI Swap screen, with manual status refresh (routed through Tor when enabled) and entry deletion.

## Non-Goals
- GhostSwap fixed-rate API integration (waiting on GhostSwap API key; GhostSwap continues to default to floating).
- Background auto-polling of completed swaps.
- Storing deposit or payout addresses on disk.

## Approaches Considered
1. **Store swap history inside the encrypted `.xmrw` wallet file (Selected):** Reuses Argon2id + ChaCha20-Poly1305 authenticated encryption, scopes history per wallet, eliminates plaintext metadata on disk, and follows the existing `XMRWAL02` optional-tail pattern.
2. **Separate encrypted history file:** Requires a second key/password or key-management layer and breaks per-wallet scoping.
3. **Keep plaintext `~/.xmrtui/swaps`:** Leaks swap IDs, amounts, pairs, and timestamps on disk.

## Security & Privacy Invariants
- Swap history is encrypted at rest inside `.xmrw` with AAD-authenticated ChaCha20-Poly1305.
- Deposit and payout addresses are never written to disk.
- `/set swap-save off` disables saving new swap orders and clears stored swap history from the open wallet (and removes any legacy plaintext file).
- Legacy plaintext `~/.xmrtui/swaps` is removed once migrated (or when `swap-save` is turned off).
