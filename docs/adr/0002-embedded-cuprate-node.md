# ADR-0002: Embedded Cuprate Local Node

- **Status:** Accepted
- **Date:** 2026-12-22

## Context
Linking `cuprated` directly into `xmrtui` makes the binary AGPL-3.0 and increases release build times, but eliminates separate node installation and configuration for end users.

## Decision
1. **Keep `cuprated` embedded in the default binary.** Removing setup friction for running a personal Monero node is a core product advantage.
2. **Process & RPC isolation:** The node runs as a re-exec'd child process (`--xmrtui-cuprate-node`) or user service (`/service install`) with loopback-only unrestricted RPC (`127.0.0.1` / `::1`).
3. **Onboarding flow:** New wallets start remote-first so users reach a working wallet in seconds, while the UI actively directs them to upgrade to `/local` or `/service install` for full privacy.

## Consequences
- The shipped binary remains AGPL-3.0; release builds stay heavier, accepted as the cost of one-command local-node UX.
