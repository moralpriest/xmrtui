//! Non-UI core of xmrtui.
//!
//! Keys, encrypted wallet store, background scanning, sends, daemon
//! transport, the curated node list and instant swaps all live here and
//! none of it knows what a terminal is. That is the point: `xmrtui-tui`
//! draws it and `xmrtui-mcp` exposes it to agents, both over this API.
//!
//! Anything that needs a screen belongs in the other crate.

#[cfg(feature = "bootstrap")]
pub mod bootstrap;
pub mod contacts;
pub mod kernel;
#[cfg(feature = "miner")]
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
pub mod update;
pub mod wallet;
pub mod watch;

#[cfg(feature = "local-node")]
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

/// Byte cap for JSON API responses and static ban lists (4 MiB).
pub(crate) const MAX_HTTP_BODY_JSON: usize = 4 * 1024 * 1024;

/// Byte cap for daemon RPC responses (16 MiB).
pub(crate) const MAX_HTTP_BODY_RPC: usize = 16 * 1024 * 1024;

/// Read an HTTP response body up to `max_bytes`, failing cleanly if the
/// server announces or streams more bytes than the cap.
pub(crate) async fn read_body_limited(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if let Some(len) = resp.content_length() {
        if len > max_bytes as u64 {
            return Err(format!("response body exceeds limit of {max_bytes} bytes"));
        }
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!("response body exceeds limit of {max_bytes} bytes"));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Bounded UTF-8 (lossy) text read over [`read_body_limited`].
pub(crate) async fn read_text_limited(
    resp: reqwest::Response,
    max_bytes: usize,
) -> Result<String, String> {
    let bytes = read_body_limited(resp, max_bytes).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Sanitize a raw error body for display: drop control characters (including
/// ANSI escapes, newlines, tabs), collapse whitespace, and cap length.
pub(crate) fn sanitize_error_snippet(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_space = true;
    let mut count = 0usize;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !prev_space && count < max_chars {
                out.push(' ');
                prev_space = true;
                count += 1;
            }
            continue;
        }
        if count >= max_chars {
            break;
        }
        out.push(ch);
        prev_space = false;
        count += 1;
    }
    out.trim_end().to_string()
}

/// Best-effort chmod on Unix; no-op elsewhere.
pub(crate) fn chmod_mode(path: &std::path::Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

/// Atomically write `bytes` to `path` via a unique sibling temp file,
/// `sync_all`, and `rename`. When `mode_0600` is true, the temp file is
/// created with mode `0600` on Unix before any bytes are written so there is
/// no TOCTOU window where another user could read it.
pub(crate) fn write_atomic(
    path: &std::path::Path,
    bytes: &[u8],
    mode_0600: bool,
) -> std::io::Result<()> {
    use rand_core::{OsRng, RngCore as _};
    use std::io::Write as _;

    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(dir)?;

    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("tmp");
    let pid = std::process::id();

    let mut last_err = None;
    let mut tmp_path = None;
    let mut file = None;
    for _ in 0..16 {
        let mut nonce = [0u8; 8];
        OsRng.fill_bytes(&mut nonce);
        let candidate = dir.join(format!(".{file_name}.tmp.{pid}.{}", hex::encode(nonce)));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        if mode_0600 {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(f) => {
                tmp_path = Some(candidate);
                file = Some(f);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                last_err = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    let (tmp_path, mut file) = match (tmp_path, file) {
        (Some(p), Some(f)) => (p, f),
        _ => {
            return Err(last_err.unwrap_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::AlreadyExists, "temp file collision")
            }));
        }
    };

    let res = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if mode_0600 {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600))?;
            }
        }
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_sets_0600_and_replaces_existing() {
        let dir = std::env::temp_dir().join(format!("xmrtui-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("secret.txt");
        write_atomic(&path, b"first", true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            // Loosen existing permissions and ensure a subsequent atomic write tightens them.
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        write_atomic(&path, b"second", true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_error_snippet_strips_controls_and_truncates() {
        assert_eq!(
            sanitize_error_snippet("bad\x1b[31m\r\n\tgateway\0!", 200),
            "bad [31m gateway !"
        );
        assert_eq!(sanitize_error_snippet("abcdef", 4), "abcd");
    }

    #[tokio::test]
    async fn read_body_limited_rejects_oversized_response() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let _ = sock.read(&mut buf).await;
            let body = "x".repeat(256);
            let res = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(res.as_bytes()).await;
        });

        let client = crate::tor::client_builder().build().unwrap();
        let resp = client.get(format!("http://{addr}")).send().await.unwrap();
        let err = read_body_limited(resp, 64).await.unwrap_err();
        assert!(err.contains("exceeds limit"), "{err}");
    }
}
