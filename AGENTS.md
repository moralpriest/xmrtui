## Agent skills

### Issue tracker

Issues and specs live as GitHub issues in `moralpriest/xmrtui` (via the `gh` CLI). See `docs/agents/issue-tracker.md`.

### Triage labels

Default vocabulary: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context layout (`GLOSSARY.md` at repo root, ADRs in `docs/adr/`). See `docs/agents/domain.md`.

### Compute & build hygiene

- **Share build artifacts across worktrees:** When working in a git worktree, set `CARGO_TARGET_DIR=/home/priest/Projects/xmrtui/target` (or configure `sccache`) so parallel agents do not recompile ~400 dependencies (`cuprated`, `iroh`, `randomx-rs`, `tokio`) from scratch.
- **Scope iteration checks:** Run `cargo check -p <crate>` / `cargo test -p <crate>` on the crate you are editing first; run `--workspace` once before finishing.
- **Use `lld` on Linux:** When `ld.lld` is installed, pass `RUSTFLAGS="-C link-arg=-fuse-ld=lld"` to cut link CPU and peak RAM.
- **Prefer `cargo-nextest`:** Use `cargo nextest run` when installed (faster parallel test execution than `cargo test`).
