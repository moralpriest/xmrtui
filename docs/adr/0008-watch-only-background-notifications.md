# ADR-0008: Watch-Only Background Payment Notifications

- **Status:** Accepted
- **Date:** 2026-12-23

## Context

Users want desktop alerts when incoming Monero payments arrive while the TUI is closed, without running a resident spending-wallet daemon or keeping spend keys unlocked on disk.

## Decision

1. **Dedicated watch-only copy (`~/.xmrtui/watch-<net>.xmrw`):**
   - `/watch enable [mins]` provisions a separate view-only wallet copy (view key only, never the spend key) encrypted under a fresh 32-byte random hex password stored in `~/.xmrtui/watch-<net>.pass` (`0600`).
2. **One-shot headless sync mode (`xmrtui --watch-sync`):**
   - `watch::run_once` calls `require_watch_only` and refuses to run against any spending wallet.
   - Invoked periodically (default every 3 minutes) by a native OS user timer (Linux systemd user timer, macOS `launchd` LaunchAgent, Windows Task Scheduler task), scans new blocks, fires a desktop notification (`notify-send`, `osascript`, Windows Toast, or `termux-notification`), and exits immediately.
3. **Privacy-preserving notifications by default:**
   - Notifications omit XMR amounts unless the user sets `XMRTUI_NOTIFY_AMOUNT=1`.

## Consequences

- Incoming payment notifications work across Linux, macOS, and Windows while keeping spend keys offline and password-protected.
- Generated OS unit/script files must strip daemon URL credentials and strictly sanitize interpolated arguments (open hardening items tracked in `docs/review-report.md` H2 and H7).
