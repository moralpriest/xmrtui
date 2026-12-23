# ADR-0004: Zero-Log Swap Relay & Tor Onion Support

- **Status:** Accepted
- **Date:** 2026-12-22

## Context
Swapping via CypherGoat requires an API key. Embedding keys in the client binary allows trivial extraction, while requiring every user to register for an API key breaks out-of-the-box swaps.

## Decision
1. **Default stateless relay (`https://swap.cypher-punks.com`):** Holds the CypherGoat API key and affiliate code, forwards only `/estimate`, `/swap`, and `/transaction`, and writes zero request logs.
2. **Tor v3 onion service (`xmrtui-swap`):** Exposed directly from the loopback relay container (`127.0.0.1:8099`) with Tor PoW DDoS defense and zero Caddy/access logs.
3. **Escape hatch & transparency:** `XMRTUI_RELAY=direct` + `CYPHERGOAT_API_KEY` bypasses the relay completely. Relay usage and clearnet remote-node tradeoffs are disclosed explicitly in `SECURITY.md`.
4. **No CWD `.env` mutation:** Removed `std::env::set_var` from `swap::load_key_from_dotenv()` to avoid multi-threaded Rust UB and working-directory hijack.

## Consequences
- Swaps work out of the box without leaking API keys, while privacy-strict users can route through Tor or bypass the relay directly.
