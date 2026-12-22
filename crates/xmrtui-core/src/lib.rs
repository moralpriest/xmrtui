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

/// Resolve the user's home directory across Unix, macOS, Android, and Windows.
///
/// Checks `HOME` first (Unix/macOS/Android/MSYS), then `USERPROFILE` (Windows),
/// then `HOMEDRIVE` + `HOMEPATH` (legacy Windows). Never silently falls back to
/// `"."`, so wallets and credentials are never scattered into random working
/// directories.
pub fn home_dir() -> Option<std::path::PathBuf> {
    if let Some(h) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return Some(std::path::PathBuf::from(h));
    }
    if let Some(p) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return Some(std::path::PathBuf::from(p));
    }
    match (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH")) {
        (Some(drive), Some(path)) if !drive.is_empty() && !path.is_empty() => {
            let mut full = drive;
            full.push(path);
            Some(std::path::PathBuf::from(full))
        }
        _ => None,
    }
}

/// Apply best-effort OS process hardening before handling wallet secrets:
/// - Disable core dumps (`RLIMIT_CORE = 0`) on Unix.
/// - Disable non-root `ptrace` attachment and core dumps (`PR_SET_DUMPABLE = 0`)
///   on Linux/Android, and `PT_DENY_ATTACH` on macOS release builds.
/// - Suppress crash-dump error dialogs / WER minidumps on Windows.
///
/// Best-effort: never fails startup if the OS or sandbox restricts a syscall.
pub fn harden_process() {
    #[cfg(unix)]
    {
        let zero = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `zero` is a valid initialized `rlimit` struct.
        unsafe {
            libc::setrlimit(libc::RLIMIT_CORE, &zero);
        }
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: `PR_SET_DUMPABLE` takes a single integer flag (0 = non-dumpable).
        unsafe {
            libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
        }
    }
    #[cfg(all(target_os = "macos", not(debug_assertions)))]
    {
        // SAFETY: `PT_DENY_ATTACH` is a standard macOS ptrace request with null args.
        unsafe {
            libc::ptrace(libc::PT_DENY_ATTACH, 0, std::ptr::null_mut(), 0);
        }
    }
    #[cfg(target_os = "windows")]
    {
        const SEM_NOGPFAULTERRORBOX: u32 = 0x0002;
        extern "system" {
            fn SetErrorMode(u_mode: u32) -> u32;
        }
        // SAFETY: `SetErrorMode` is a standard kernel32 API taking a bitmask.
        unsafe {
            SetErrorMode(SEM_NOGPFAULTERRORBOX);
        }
    }
}

/// Best-effort lock of a sensitive byte slice into physical RAM so the OS does
/// not page it out to unencrypted swap.
pub fn mlock_slice(bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    #[cfg(unix)]
    {
        // SAFETY: `bytes` is a valid readable slice for the duration of the call.
        unsafe {
            libc::mlock(bytes.as_ptr().cast(), bytes.len());
        }
    }
    #[cfg(target_os = "windows")]
    {
        extern "system" {
            fn VirtualLock(lp_address: *const core::ffi::c_void, dw_size: usize) -> i32;
        }
        // SAFETY: `bytes` is a valid readable slice for the duration of the call.
        unsafe {
            VirtualLock(bytes.as_ptr().cast(), bytes.len());
        }
    }
}

/// Unlock a byte slice previously passed to [`mlock_slice`].
pub fn munlock_slice(bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    #[cfg(unix)]
    {
        // SAFETY: `bytes` is a valid readable slice for the duration of the call.
        unsafe {
            libc::munlock(bytes.as_ptr().cast(), bytes.len());
        }
    }
    #[cfg(target_os = "windows")]
    {
        extern "system" {
            fn VirtualUnlock(lp_address: *const core::ffi::c_void, dw_size: usize) -> i32;
        }
        // SAFETY: `bytes` is a valid readable slice for the duration of the call.
        unsafe {
            VirtualUnlock(bytes.as_ptr().cast(), bytes.len());
        }
    }
}
