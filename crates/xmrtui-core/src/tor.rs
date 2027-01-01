//! Reaching `.onion` daemons through a Tor SOCKS5 proxy.
//!
//! The daemon client is built on hyper's clearnet connector, which cannot
//! perform a SOCKS handshake or resolve an onion name. So an onion daemon
//! is reached the other way round: a listener on `127.0.0.1` speaks plain
//! HTTP to the client and, for every connection, opens a SOCKS5 tunnel to
//! the onion and copies bytes. The client dials `http://127.0.0.1:<port>`
//! and knows nothing about Tor.
//!
//! The mode lives in `~/.xmrtui/tor`:
//!
//! ```text
//! off    clearnet only, onion refused
//! on     onion daemons and external HTTP (price/swap) through Tor, clearnet daemons direct
//! only   all non-loopback traffic through Tor, clearnet daemons refused (loopback still allowed)
//! ```
//!
//! `only` fails closed on purpose: talking to a public node directly is
//! exactly the leak Tor was turned on to prevent. Loopback is exempt
//! because a local or embedded daemon never leaves the machine.
//!
//! Price and swap requests go through the proxy directly (reqwest speaks
//! SOCKS5 itself), so `only` does not leak them either.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Where a locally running Tor listens by default.
pub const DEFAULT_SOCKS: &str = "127.0.0.1:9050";

/// Overrides [`DEFAULT_SOCKS`]; some installs use 9150 (Tor Browser).
pub const SOCKS_ENV: &str = "XMRTUI_TOR_SOCKS";

/// How long a SOCKS handshake may take before the daemon dial is failed.
const SOCKS_TIMEOUT: Duration = Duration::from_secs(30);

/// What a failed proxy dial is shortened to on screen. It is a constant
/// so the Node pane can recognise the failure and explain the fix, rather
/// than matching prose that a reword would silently break.
pub const NOT_RUNNING: &str = "tor not running";

/// Whether a dial error means the SOCKS proxy was not there at all, as
/// opposed to the onion itself refusing the connection.
pub fn proxy_missing(error: &str) -> bool {
    error.contains("is tor running?")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mode {
    /// Never use Tor; a `.onion` daemon is refused.
    #[default]
    Off,
    /// Use Tor for `.onion`, clearnet direct.
    On,
    /// Use Tor for everything worth hiding; clearnet is refused.
    Only,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::On => "on",
            Mode::Only => "only",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        match s.trim().to_lowercase().as_str() {
            "off" => Some(Mode::Off),
            "on" => Some(Mode::On),
            "only" => Some(Mode::Only),
            _ => None,
        }
    }
}

pub fn path() -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xmrtui")
        .join("tor")
}

/// The configured mode, or `off` for a missing or unreadable file.
pub fn mode() -> Mode {
    mode_in(&path())
}

/// Persist the mode. No secret is stored, but the file still says how much
/// the user cares about being seen, so it is not world-readable.
pub fn set_mode(m: Mode) -> Result<(), String> {
    set_mode_in(&path(), m)?;
    if m == Mode::Off {
        clear_bridges();
    }
    Ok(())
}

fn mode_in(path: &std::path::Path) -> Mode {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| Mode::parse(s.lines().next().unwrap_or("")))
        .unwrap_or_default()
}

fn set_mode_in(path: &std::path::Path, m: Mode) -> Result<(), String> {
    crate::write_atomic(path, format!("{}\n", m.name()).as_bytes(), true)
        .map_err(|e| format!("tor: {e}"))
}

/// The SOCKS5 endpoint: `XMRTUI_TOR_SOCKS`, else Tor's usual port.
pub fn socks_addr() -> String {
    std::env::var(SOCKS_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_SOCKS.to_string())
}

/// `socks5h://…` for reqwest, when Tor is on. `None` means direct.
pub fn proxy_url() -> Option<String> {
    match mode() {
        Mode::Off => None,
        _ => Some(format!("socks5h://{}", socks_addr())),
    }
}

/// Route a reqwest client through Tor when it is on. `socks5h` makes the
/// proxy resolve the name, which is what keeps a leak from happening at
/// the local resolver. A mode of `off` leaves the builder untouched.
///
/// Fails closed: a proxy that cannot even be constructed (or `only`
/// mode) is an error, never a silent clearnet fallback — the old
/// `.ok()` dropped the proxy and sent the request out in the clear.
/// Returns the builder itself when Tor is `off` (direct is the intent
/// then). Loopback still bypasses the proxy via `no_proxy`, so a local
/// or embedded daemon never detours through Tor.
pub fn proxy_builder_result(
    builder: reqwest::ClientBuilder,
) -> Result<reqwest::ClientBuilder, String> {
    match proxy_url() {
        None => Ok(builder),
        Some(p) => {
            let proxy = reqwest::Proxy::all(&p).map_err(|e| format!("tor proxy: {e}"))?;
            let no_proxy = reqwest::NoProxy::from_string("127.0.0.1,::1,localhost")
                .ok_or_else(|| "tor proxy: bad no-proxy list".to_string())?;
            Ok(builder.proxy(proxy.no_proxy(Some(no_proxy))))
        }
    }
}

/// [`proxy_builder_result`] for call sites that build a client once and
/// have no error channel. On a proxy misconfiguration it substitutes a dead
/// SOCKS endpoint on the caller's builder (preserving timeouts and headers)
/// so every request fails closed instead of silently going out over clearnet.
pub fn proxy_builder(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    let Some(p) = proxy_url() else {
        return builder;
    };
    let proxy = reqwest::Proxy::all(&p)
        .ok()
        .and_then(|proxy| {
            reqwest::NoProxy::from_string("127.0.0.1,::1,localhost")
                .map(|no_proxy| proxy.no_proxy(Some(no_proxy)))
        })
        .unwrap_or_else(|| reqwest::Proxy::all("socks5h://127.0.0.1:1").expect("static proxy"));
    builder.proxy(proxy)
}

/// A client builder with rustls' process-wide crypto provider installed.
///
/// reqwest 0.13 no longer picks a TLS provider on its own when the
/// `rustls-no-provider` feature is used, and the Monero crates already
/// pull in `ring`, so that is the one to install: one provider keeps
/// rustls from refusing to start. `install_default` fails harmlessly when
/// it is already set, which is why the result is dropped.
pub fn client_builder() -> reqwest::ClientBuilder {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        // `ring` is deprecated in rustls only for lacking post-quantum
        // algorithms. It is what the Monero transport is built against,
        // so using it keeps a single provider in the process.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
    let builder = reqwest::Client::builder();
    // On Android reqwest verifies through `rustls-platform-verifier`, which
    // calls into Java over JNI and fails in a plain CLI process such as
    // Termux. With the device's roots handed over, rustls verifies them
    // itself and JNI is never touched.
    #[cfg(target_os = "android")]
    let builder = builder.tls_certs_only(android_root_certs().iter().cloned());
    builder
}

/// The CA roots a Termux or Android CLI process can read, parsed once.
#[cfg(target_os = "android")]
fn android_root_certs() -> &'static [reqwest::Certificate] {
    static CERTS: OnceLock<Vec<reqwest::Certificate>> = OnceLock::new();
    CERTS.get_or_init(|| {
        let mut files: Vec<PathBuf> = Vec::new();
        let mut push_unique = |path: PathBuf| {
            if !files.contains(&path) {
                files.push(path);
            }
        };
        if let Some(f) = std::env::var_os("SSL_CERT_FILE") {
            push_unique(f.into());
        }
        if let Some(prefix) = std::env::var_os("PREFIX") {
            push_unique(PathBuf::from(prefix).join("etc/tls/cert.pem"));
        }
        push_unique("/data/data/com.termux/files/usr/etc/tls/cert.pem".into());
        let mut dirs: Vec<PathBuf> = std::env::var_os("SSL_CERT_DIR")
            .map(|d| std::env::split_paths(&d).collect())
            .unwrap_or_default();
        dirs.push("/apex/com.android.conscrypt/cacerts".into());
        dirs.push("/system/etc/security/cacerts".into());
        load_pem_certs_from_paths(&files, &dirs)
    })
}

/// Every certificate in the PEM bundles at `files` and in the regular files
/// directly inside `dirs`. Unreadable or malformed entries are skipped so
/// one bad file cannot cost the rest.
#[cfg(any(target_os = "android", test))]
fn load_pem_certs_from_paths(files: &[PathBuf], dirs: &[PathBuf]) -> Vec<reqwest::Certificate> {
    let dir_files = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file());
    files
        .iter()
        .cloned()
        .chain(dir_files)
        .filter_map(|path| std::fs::read(path).ok())
        .filter_map(|pem| reqwest::Certificate::from_pem_bundle(&pem).ok())
        .flatten()
        .collect()
}

/// True for a daemon URL that can only be reached through Tor.
pub fn is_onion(url: &str) -> bool {
    url_host_port(url).is_some_and(|(host, _)| is_onion_host(&host))
}

pub(crate) fn is_onion_host(host: &str) -> bool {
    host.trim_end_matches('.')
        .to_lowercase()
        .ends_with(".onion")
}

/// True ONLY for `localhost` (case-insensitive) or a valid loopback IP address
/// (`127.0.0.0/8` or `::1`). Hostnames like `127.attacker.com` or
/// `127.0.0.1.nip.io` return `false`.
pub(crate) fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim();
    let h = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    if h.eq_ignore_ascii_case("localhost") {
        return true;
    }
    h.parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

/// Extract the `host[:port]` authority from a URL or bare host string,
/// stripping scheme, userinfo (`user:pass@`), and path/query/fragment
/// (`['/', '?', '#']`).
pub(crate) fn parse_authority(url: &str) -> Option<&str> {
    let trimmed = url.trim();
    let rest = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority)
        .trim();
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

/// Parse `(host, port)` from a URL or `host:port` string, handling IPv6
/// brackets (`[::1]:18081`). When no port is present, falls back to
/// `default_port` if provided.
pub(crate) fn parse_host_port(input: &str, default_port: Option<u16>) -> Option<(String, u16)> {
    let authority = parse_authority(input)?;
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        if host.is_empty() {
            return None;
        }
        let port = if tail.is_empty() {
            default_port?
        } else {
            tail.strip_prefix(':')?.parse::<u16>().ok()?
        };
        return Some((host.to_string(), port));
    }
    if let Some((host, port_str)) = authority.rsplit_once(':') {
        if host.is_empty() || host.contains(':') {
            // Unbracketed IPv6 literal with no port is only valid if a default port exists.
            if let (Some(port), Ok(_)) = (default_port, authority.parse::<std::net::Ipv6Addr>()) {
                return Some((authority.to_string(), port));
            }
            return None;
        }
        let port = port_str.parse::<u16>().ok()?;
        return Some((host.to_string(), port));
    }
    Some((authority.to_string(), default_port?))
}

/// `host:port` out of an `http://` or `https://` URL, using the scheme's
/// default port when omitted.
pub(crate) fn url_host_port(url: &str) -> Option<(String, u16)> {
    let trimmed = url.trim();
    let default = match trimmed.split_once("://") {
        Some((scheme, _)) if scheme.eq_ignore_ascii_case("https") => 443,
        _ => 80,
    };
    parse_host_port(trimmed, Some(default))
}

/// Parse an explicit `host:port` (or `[ipv6]:port`) address with no default port.
pub(crate) fn split_host_port(addr: &str) -> Option<(String, u16)> {
    parse_host_port(addr, None)
}

/// The URL to actually dial for `url`.
///
/// Clearnet URLs come back unchanged (or are refused in `only` mode); an
/// onion URL comes back as a loopback bridge that tunnels through SOCKS.
/// Calling it twice with the same daemon reuses the one bridge.
pub async fn dial(url: &str) -> Result<String, String> {
    dial_with(url, mode(), &socks_addr()).await
}

async fn dial_with(url: &str, mode: Mode, proxy: &str) -> Result<String, String> {
    let (host, port) = url_host_port(url).ok_or_else(|| format!("not a daemon url: {url}"))?;
    if !is_onion_host(&host) {
        if mode == Mode::Only && !is_loopback_host(&host) {
            return Err(format!(
                "tor only: refusing clearnet {host} — /set tor on to allow it"
            ));
        }
        return Ok(url.to_string());
    }
    if mode == Mode::Off {
        return Err("a .onion daemon needs tor — /set tor on".to_string());
    }
    if url.trim_start().to_lowercase().starts_with("https://") {
        // The bridge hands a plain socket to the client; TLS would expect
        // a handshake this side of the tunnel. Onion daemons are http.
        return Err("onion daemons are http, not https".to_string());
    }
    let key = (proxy.to_string(), format!("{host}:{port}"));
    if let Some((base, _)) = bridges()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
    {
        return Ok(base.clone());
    }
    // A stopped proxy is the common failure, and it would otherwise show
    // up later as a closed connection with no hint that Tor is the
    // missing piece. The probe is a plain local TCP connect.
    probe(proxy, Duration::from_secs(5)).await?;
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("tor bridge: {e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("tor bridge: {e}"))?;
    let base = format!("http://{addr}");
    let proxy_owned = proxy.to_string();
    let handle = tokio::spawn(serve(listener, host, port, proxy_owned));
    let abort = handle.abort_handle();
    // Four lanes dial the same daemon at once; the second check keeps one
    // bridge rather than four, and the loser's task is aborted here.
    {
        let mut map = bridges().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((existing, _)) = map.get(&key) {
            abort.abort();
            return Ok(existing.clone());
        }
        map.insert(key, (base.clone(), abort));
    }
    Ok(base)
}

/// The configured proxy, when there is one, is accepting connections.
///
/// A request routed through a stopped Tor fails as a generic connection
/// error once the client gives up; a plain local connect names the process
/// that is missing and costs milliseconds. Callers use this before a
/// request they cannot cheaply repeat (a swap, not a price poll).
pub async fn reachable() -> Result<(), String> {
    reachable_with(mode(), &socks_addr()).await
}

/// The gate itself, with the mode and endpoint passed in so it can be
/// tested without a `~/.xmrtui/tor` (the same reason `dial_with` exists).
async fn reachable_with(mode: Mode, proxy: &str) -> Result<(), String> {
    match mode {
        Mode::Off => Ok(()),
        _ => probe(proxy, Duration::from_secs(3)).await,
    }
}

/// Bring a local Tor up for a mode that needs one.
///
/// Switching Tor on is only useful with a proxy to talk to, so starting
/// one belongs to the switch rather than to a separate manual step. The
/// order is the one a desktop would try: the system service first (it may
/// already be enabled, and polkit may allow the start), then the `tor`
/// binary in a private data directory under the user's home when no
/// service is installed. A proxy that already answers is left alone,
/// whatever started it, and an endpoint that is not on this machine is
/// never second-guessed.
///
/// The spawned Tor runs in its own session, so closing the terminal that
/// started it does not take the proxy — and every dial through it — down.
pub async fn start_local() -> Result<String, String> {
    let socks = socks_addr();
    // Two switches in a row must not race two Tor processes onto one port.
    let _serial = start_lock().lock().await;
    if reachable().await.is_ok() {
        return Ok(format!("tor socks {socks} is already up"));
    }
    #[cfg(not(target_os = "android"))]
    let why = match start_service(&socks).await {
        Ok(up) => return Ok(up),
        Err(why) => why,
    };
    // Android has no systemd: Termux goes straight to `tor` on `PATH`.
    #[cfg(target_os = "android")]
    let why: Vec<String> = Vec::new();
    if local_port(&socks).is_none() {
        return Err(format!(
            "tor socks {socks} is not on this machine — start tor there"
        ));
    }
    let dir = data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("tor data dir {}: {e}", dir.display()))?;
    crate::chmod_mode(&dir, 0o700);
    let log = log_path();
    if let Some(parent) = log.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let f = opts
            .open(&log)
            .map_err(|e| format!("tor log {}: {e}", log.display()))?;
        crate::chmod_mode(&log, 0o600);
        f
    };
    let copy = file
        .try_clone()
        .map_err(|e| format!("tor log {}: {e}", log.display()))?;
    // The system torrc belongs to the system service: it may ask Tor to
    // drop to another user (only root can) and it points at the system
    // data directory. An unprivileged Tor reads an empty config of its
    // own instead, next to the state it is about to create.
    let torrc = dir.join("torrc");
    if !torrc.exists() {
        crate::write_atomic(&torrc, b"", true)
            .map_err(|e| format!("tor config {}: {e}", torrc.display()))?;
    } else {
        crate::chmod_mode(&torrc, 0o600);
    }
    let mut cmd = std::process::Command::new("tor");
    cmd.arg("-f").arg(&torrc);
    cmd.arg("--SocksPort")
        .arg(&socks)
        .arg("--DataDirectory")
        .arg(&dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(file))
        .stderr(std::process::Stdio::from(copy));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid` is async-signal-safe and touches no state the
        // parent relies on; it only detaches the child into a new session.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    let mut child = tokio::process::Command::from(cmd).spawn().map_err(|e| {
        if why.is_empty() {
            format!("could not start tor ({e}) — start it yourself")
        } else {
            format!(
                "could not start tor ({e}; {}) — start it yourself",
                why.join("; ")
            )
        }
    })?;
    let pid = child.id().unwrap_or_default();
    // Remembered so `/tor off` can end this proxy and only this one.
    remember_pid(pid);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        if reachable().await.is_ok() {
            return Ok(format!(
                "started tor (pid {pid}) — socks {socks} is up; dials may need a few seconds to bootstrap"
            ));
        }
        if let Ok(Some(status)) = child.try_wait() {
            forget_pid();
            return Err(format!("tor exited ({status}) — see {}", log.display()));
        }
        if tokio::time::Instant::now() >= deadline {
            let _ = child.kill().await;
            let _ = child.wait().await;
            forget_pid();
            return Err(format!(
                "tor started, but socks {socks} did not answer — see {}",
                log.display()
            ));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn start_lock() -> &'static tokio::sync::Mutex<()> {
    static START: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    START.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// How long a `systemctl start tor` attempt may run before it is killed.
#[cfg(not(target_os = "android"))]
const SERVICE_TIMEOUT: Duration = Duration::from_secs(15);

/// Try the system Tor service, user unit first. `Err` carries why each
/// attempt did not bring the proxy up.
#[cfg(not(target_os = "android"))]
async fn start_service(socks: &str) -> Result<String, Vec<String>> {
    let mut why = Vec::new();
    for args in [
        &["--user", "--no-ask-password", "start", "tor"][..],
        &["--no-ask-password", "start", "tor"][..],
    ] {
        match service("systemctl", args).await {
            Ok(()) => {
                if reachable().await.is_ok() {
                    return Ok(format!("started the tor service — socks {socks} is up"));
                }
                why.push(format!(
                    "systemctl {} started, but nothing answered",
                    args.join(" ")
                ));
            }
            Err(e) => why.push(e),
        }
    }
    Err(why)
}

/// Run a starter command with a hard timeout and keep its first error line,
/// so a wedged or polkit-blocked `systemctl` never hangs the caller.
#[cfg(not(target_os = "android"))]
async fn service(program: &str, args: &[&str]) -> Result<(), String> {
    let shown = format!("{program} {}", args.join(" "));
    let mut child = tokio::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("{shown}: {e}"))?;
    let mut stderr_pipe = child.stderr.take();
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf).await;
        }
        buf
    });
    let status = match tokio::time::timeout(SERVICE_TIMEOUT, child.wait()).await {
        Ok(Ok(status)) => status,
        Ok(Err(e)) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(format!("{shown}: {e}"));
        }
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(format!(
                "{shown}: timed out after {}s",
                SERVICE_TIMEOUT.as_secs()
            ));
        }
    };
    if status.success() {
        return Ok(());
    }
    let stderr_bytes = stderr_task.await.unwrap_or_default();
    let stderr = String::from_utf8_lossy(&stderr_bytes);
    let line = stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("failed");
    Err(format!("{shown}: {line}"))
}

/// The port to start a local Tor on, when the SOCKS endpoint is loopback.
fn local_port(addr: &str) -> Option<u16> {
    let (host, port) = split_host_port(addr)?;
    if !is_loopback_host(&host) {
        return None;
    }
    Some(port)
}

/// Where a Tor this app starts keeps its state, next to the other XDG data
/// so a system Tor's `/var/lib/tor` is never touched.
fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            crate::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".local")
                .join("share")
        });
    base.join("xmrtui").join("tor")
}

/// How much of the log tail is read for a bootstrap line. Tor writes its
/// progress every few seconds while starting, so the answer is at the end;
/// a long-running proxy would otherwise hand back megabytes for one line.
const LOG_TAIL: u64 = 16 * 1024;

/// One reading of Tor's bootstrap progress.
///
/// Tor reports this only to its own log (`Bootstrapped 45%
/// (loading_descriptors)`), which is enough to tell a proxy that answers
/// but has no circuits yet from one that is ready.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bootstrap {
    pub percent: u8,
    /// Tor's own name for the step, e.g. `loading_descriptors`. Empty when
    /// the log line did not carry one.
    pub phase: String,
}

impl Bootstrap {
    pub fn done(&self) -> bool {
        self.percent >= 100
    }
}

/// The latest bootstrap line in the log of the Tor this app started.
///
/// A system Tor logs to the journal and a Tor Browser to its own files;
/// neither is this app's to read out, so they stay at up/down.
pub fn bootstrap() -> Option<Bootstrap> {
    log_tail(&log_path())?
        .lines()
        .rev()
        .find_map(parse_bootstrap)
}

fn parse_bootstrap(line: &str) -> Option<Bootstrap> {
    let (_, rest) = line.split_once("Bootstrapped ")?;
    let (pct, tail) = rest.split_once('%')?;
    let percent: u8 = pct.trim().parse().ok()?;
    if percent > 100 {
        return None;
    }
    let phase = tail
        .trim_start()
        .strip_prefix('(')
        .and_then(|t| t.split_once(')'))
        .map(|(p, _)| p.to_string())
        .unwrap_or_default();
    Some(Bootstrap { percent, phase })
}

fn log_tail(path: &std::path::Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(LOG_TAIL)))
        .ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// End the Tor this app started, and only that one.
///
/// The pid is written when the child is spawned, so a proxy a system
/// service, Tor Browser or another terminal brought up has no record here
/// and is left running. The pid is checked against our own data directory
/// before it is signalled: after a reboot the number may belong to
/// something else entirely, and killing that would be worse than leaving a
/// stray proxy.
///
/// `None` means there was nothing of ours to stop.
pub async fn stop_local() -> Result<Option<u32>, String> {
    let Some(pid) = remembered_pid() else {
        return Ok(None);
    };
    if owns(pid) != Some(true) {
        forget_pid();
        return Ok(None);
    }
    if !terminate(pid) {
        forget_pid();
        return Ok(None);
    }
    // Tor closes its listeners promptly; waiting for the endpoint to go
    // means a `/tor on` straight after does not race a dying proxy for
    // the port. The process may linger as a zombie until reaped, so the
    // port is the signal that matters.
    let socks = socks_addr();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if !alive(pid) || probe(&socks, Duration::from_millis(250)).await.is_err() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    forget_pid();
    // `owns` returning `Some(true)` guarantees the pid was positive.
    Ok(Some(pid as u32))
}

fn pid_path() -> PathBuf {
    path().with_file_name("tor.pid")
}

fn log_path() -> PathBuf {
    path().with_file_name("tor.log")
}

fn remembered_pid() -> Option<i32> {
    std::fs::read_to_string(pid_path())
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn remember_pid(pid: u32) {
    if pid == 0 {
        return;
    }
    // Best effort: failing here only costs `/tor off` the ability to stop
    // the proxy, which the user can still do themselves.
    let _ = crate::write_atomic(&pid_path(), format!("{pid}\n").as_bytes(), true);
}

fn forget_pid() {
    let _ = std::fs::remove_file(pid_path());
}

/// Whether `pid` is the Tor this app spawns, judged by its command line:
/// `None` when that cannot be read (the process is gone, or there is no
/// `/proc` or `ps` to ask).
#[cfg(unix)]
fn owns(pid: i32) -> Option<bool> {
    if pid <= 0 {
        return None;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let cmd = {
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        String::from_utf8_lossy(&cmdline).replace('\0', " ")
    };
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let cmd = {
        let out = std::process::Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "command="])
            .stdin(std::process::Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if text.is_empty() {
            return None;
        }
        text
    };
    Some(cmd.contains("tor") && cmd.contains(data_dir().to_string_lossy().as_ref()))
}

#[cfg(not(unix))]
fn owns(_pid: i32) -> Option<bool> {
    None
}

#[cfg(unix)]
fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 performs the permission and existence check only.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[cfg(not(unix))]
fn alive(_pid: i32) -> bool {
    false
}

#[cfg(unix)]
fn terminate(pid: i32) -> bool {
    // SAFETY: SIGTERM has the default action for a process this app owns.
    unsafe { libc::kill(pid, libc::SIGTERM) == 0 }
}

#[cfg(not(unix))]
fn terminate(_pid: i32) -> bool {
    false
}

include!("tor_parts/01.rs");

#[cfg(test)]
#[path = "tor_tests.rs"]
mod tests;
