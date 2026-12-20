//! Non-UI core of xmrtui.
//!
//! Keys, encrypted wallet store, background scanning, sends, daemon
//! transport, the curated node list and instant swaps all live here and
//! none of it knows what a terminal is. That is the point: `xmrtui-tui`
//! draws it and `xmrtui-mcp` exposes it to agents, both over this API.
//!
//! Anything that needs a screen belongs in the other crate.

pub mod contacts;
pub mod miner;
pub mod node_auth;
pub mod nodes;
pub mod openalias;
pub(crate) mod os_unit;
pub mod price;
pub mod session;
pub mod swap;
pub mod time;
pub mod tor;
pub mod wallet;
pub mod watch;

pub mod local;

/// Cap glibc's per-thread malloc arenas.
///
/// Tokio starts one worker per core, and glibc gives every thread that
/// mallocs its own 64 MiB arena that never shrinks. A scan allocates a
/// whole batch's blocks inside whichever worker fetched it, so without a
/// cap the resident set ratchets up to arenas × batch: RSS climbed to
/// ~300 MiB after a restore and stayed there. Four are enough for the
/// concurrent fetches.
///
/// The limit is read from the environment only during allocator start-up,
/// which happens before `main`, so setting `MALLOC_ARENA_MAX` inside the
/// process has no effect. `mallopt` is the runtime equivalent and applies
/// to arenas created after it; an explicit `MALLOC_ARENA_MAX` still wins.
/// Call this before starting a runtime.
pub fn cap_malloc_arenas() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        if std::env::var_os("MALLOC_ARENA_MAX").is_some() {
            return;
        }
        // SAFETY: `mallopt` only adjusts glibc allocator state. Callers use
        // this before worker threads exist, so no allocation races it.
        unsafe {
            libc::mallopt(libc::M_ARENA_MAX, 4);
        }
    }
}

/// Hand the allocator's free pages back to the OS.
///
/// A scan batch allocates its blocks, applies them and drops them; the
/// memory stays resident in the thread's arena afterwards, which is why
/// RSS sat at ~300 MiB once the restore finished. Called when a batch is
/// done, this returns those pages instead of waiting for a new batch to
/// reuse them. Cheap enough to do once per batch: a handful of `madvise`
/// calls over an otherwise idle interned heap.
pub fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: `malloc_trim` only walks glibc's own free lists and
        // releases pages; it touches no caller memory.
        unsafe {
            libc::malloc_trim(0);
        }
    }
}
