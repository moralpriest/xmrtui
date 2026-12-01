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
//! on     onion through Tor, clearnet as before
//! only   onion through Tor, clearnet refused (loopback still allowed)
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
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".xmrtui").join("tor")
}

/// The configured mode, or `off` for a missing or unreadable file.
pub fn mode() -> Mode {
    mode_in(&path())
}

/// Persist the mode. No secret is stored, but the file still says how much
/// the user cares about being seen, so it is not world-readable.
pub fn set_mode(m: Mode) -> Result<(), String> {
    set_mode_in(&path(), m)
}

fn mode_in(path: &std::path::Path) -> Mode {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| Mode::parse(s.lines().next().unwrap_or("")))
        .unwrap_or_default()
}

fn set_mode_in(path: &std::path::Path, m: Mode) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("tor dir: {e}"))?;
    }
    std::fs::write(path, format!("{}\n", m.name())).map_err(|e| format!("tor: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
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
pub fn proxy_builder(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    match proxy_url().and_then(|p| reqwest::Proxy::all(p).ok()) {
        Some(proxy) => builder.proxy(proxy),
        None => builder,
    }
}

/// True for a daemon URL that can only be reached through Tor.
pub fn is_onion(url: &str) -> bool {
    host_port(url).is_some_and(|(host, _)| is_onion_host(&host))
}

fn is_onion_host(host: &str) -> bool {
    host.trim_end_matches('.')
        .to_lowercase()
        .ends_with(".onion")
}

fn is_loopback(host: &str) -> bool {
    let h = host.trim_matches(['[', ']']).to_lowercase();
    h == "localhost" || h == "::1" || h.starts_with("127.")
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
    let (host, port) = host_port(url).ok_or_else(|| format!("not a daemon url: {url}"))?;
    if !is_onion_host(&host) {
        if mode == Mode::Only && !is_loopback(&host) {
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
    let key = format!("{host}:{port}");
    if let Some(base) = bridges().lock().unwrap().get(&key) {
        return Ok(base.clone());
    }
    // A stopped proxy is the common failure, and it would otherwise show
    // up later as a closed connection with no hint that Tor is the
    // missing piece. The probe is a plain local TCP connect.
    match tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(proxy)).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => return Err(format!("tor socks {proxy}: {e} (is tor running?)")),
        Err(_) => {
            return Err(format!(
                "tor socks {proxy}: not answering (is tor running?)"
            ))
        }
    }
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("tor bridge: {e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("tor bridge: {e}"))?;
    let base = format!("http://{addr}");
    // Four lanes dial the same daemon at once; the second check keeps one
    // bridge rather than four, and the loser's listener is dropped here.
    {
        let mut map = bridges().lock().unwrap();
        if let Some(existing) = map.get(&key) {
            return Ok(existing.clone());
        }
        map.insert(key.clone(), base.clone());
    }
    let proxy = proxy.to_string();
    tokio::spawn(serve(listener, key, proxy));
    Ok(base)
}

fn bridges() -> &'static Mutex<HashMap<String, String>> {
    static BRIDGES: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    BRIDGES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `host:port` out of an `http://` URL, with the scheme's default port.
fn host_port(url: &str) -> Option<(String, u16)> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed.split_once("://").unwrap_or(("http", trimmed));
    let default = if scheme.eq_ignore_ascii_case("https") {
        443
    } else {
        80
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    if authority.is_empty() {
        return None;
    }
    // `[::1]:18081` keeps its brackets off the host but on the split.
    if let Some(end) = authority.strip_prefix('[') {
        let (host, tail) = end.split_once(']')?;
        let port = tail
            .strip_prefix(':')
            .and_then(|p| p.parse().ok())
            .unwrap_or(default);
        return Some((host.to_string(), port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => Some((host.to_string(), port.parse().ok()?)),
        None => Some((authority.to_string(), default)),
    }
}

/// Accept HTTP connections on the bridge and tunnel each through SOCKS.
async fn serve(listener: TcpListener, target: String, proxy: String) {
    loop {
        let Ok((mut inbound, _)) = listener.accept().await else {
            return;
        };
        let target = target.clone();
        let proxy = proxy.clone();
        tokio::spawn(async move {
            let Some((host, port)) = split_host_port(&target) else {
                return;
            };
            let Ok(mut outbound) = socks_connect(&proxy, &host, port).await else {
                return;
            };
            let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
        });
    }
}

fn split_host_port(s: &str) -> Option<(String, u16)> {
    let (host, port) = s.rsplit_once(':')?;
    Some((host.to_string(), port.parse().ok()?))
}

/// Open a TCP tunnel to `host:port` through the SOCKS5 proxy at `proxy`.
///
/// The name is sent to the proxy unresolved (ATYP 3), which is the only
/// way an onion name can work at all.
pub async fn socks_connect(proxy: &str, host: &str, port: u16) -> Result<TcpStream, String> {
    let mut stream = tokio::time::timeout(SOCKS_TIMEOUT, TcpStream::connect(proxy))
        .await
        .map_err(|_| format!("tor socks {proxy}: timed out (is tor running?)"))?
        .map_err(|e| format!("tor socks {proxy}: {e} (is tor running?)"))?;
    tokio::time::timeout(SOCKS_TIMEOUT, handshake(&mut stream, host, port))
        .await
        .map_err(|_| format!("tor socks {proxy}: handshake timed out"))??;
    Ok(stream)
}

async fn handshake(stream: &mut TcpStream, host: &str, port: u16) -> Result<(), String> {
    // Greeting: version 5, one method, "no authentication".
    stream
        .write_all(&[5, 1, 0])
        .await
        .map_err(|e| format!("socks greeting: {e}"))?;
    let mut reply = [0u8; 2];
    stream
        .read_exact(&mut reply)
        .await
        .map_err(|e| format!("socks greeting: {e}"))?;
    if reply[0] != 5 || reply[1] != 0 {
        return Err(format!(
            "socks: proxy wants authentication ({:02x}{:02x})",
            reply[0], reply[1]
        ));
    }

    // CONNECT, with the name sent as a domain so the proxy resolves it.
    let mut request = vec![5, 1, 0, 3];
    let name = host.as_bytes();
    let len = u8::try_from(name.len()).map_err(|_| "socks: hostname too long".to_string())?;
    request.push(len);
    request.extend_from_slice(name);
    request.extend_from_slice(&port.to_be_bytes());
    stream
        .write_all(&request)
        .await
        .map_err(|e| format!("socks connect: {e}"))?;

    let mut head = [0u8; 4];
    stream
        .read_exact(&mut head)
        .await
        .map_err(|e| format!("socks connect: {e}"))?;
    if head[0] != 5 || head[1] != 0 {
        return Err(match head[1] {
            1 => "socks: general failure".to_string(),
            2 => "socks: connection not allowed".to_string(),
            3 => "socks: network unreachable".to_string(),
            4 => "socks: host unreachable".to_string(),
            5 => "socks: connection refused".to_string(),
            6 => "socks: ttl expired".to_string(),
            7 => "socks: command not supported".to_string(),
            8 => "socks: address type not supported".to_string(),
            other => format!("socks: connect failed ({other})"),
        });
    }
    // Consume the bound address and port before the tunnel is clean.
    let skip = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut len = [0u8; 1];
            stream
                .read_exact(&mut len)
                .await
                .map_err(|e| format!("socks reply: {e}"))?;
            usize::from(len[0])
        }
        other => return Err(format!("socks: bad address type {other}")),
    };
    let mut junk = vec![0u8; skip + 2];
    stream
        .read_exact(&mut junk)
        .await
        .map_err(|e| format!("socks reply: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "xmrtui-tor-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ))
            .join("tor")
    }

    #[test]
    fn mode_parses_and_round_trips() {
        assert_eq!(Mode::parse("on"), Some(Mode::On));
        assert_eq!(Mode::parse(" ONLY "), Some(Mode::Only));
        assert_eq!(Mode::parse("off"), Some(Mode::Off));
        assert_eq!(Mode::parse("maybe"), None);
        let path = tmp("mode");
        assert_eq!(mode_in(&path), Mode::Off, "missing file means off");
        set_mode_in(&path, Mode::Only).expect("save");
        assert_eq!(mode_in(&path), Mode::Only);
        set_mode_in(&path, Mode::On).expect("save");
        assert_eq!(mode_in(&path), Mode::On);
    }

    #[test]
    fn urls_parse_scheme_host_port() {
        assert_eq!(
            host_port("http://abc.onion:18081"),
            Some(("abc.onion".into(), 18081))
        );
        assert_eq!(
            host_port("https://node.example/"),
            Some(("node.example".into(), 443))
        );
        assert_eq!(
            host_port("http://node.example:18089"),
            Some(("node.example".into(), 18089))
        );
        assert!(is_onion("http://abc.onion:18081"));
        assert!(!is_onion("http://abc.onion.example:18081"));
    }

    #[tokio::test]
    async fn off_refuses_onion_only_refuses_clearnet() {
        let err = dial_with("http://abc.onion:18081", Mode::Off, "127.0.0.1:1")
            .await
            .expect_err("off should refuse");
        assert!(err.contains("/set tor on"), "{err}");

        let err = dial_with("http://node.example:18081", Mode::Only, "127.0.0.1:1")
            .await
            .expect_err("only should refuse clearnet");
        assert!(err.contains("clearnet"), "{err}");

        // A local daemon never leaves the machine, so it is not a leak.
        assert_eq!(
            dial_with("http://127.0.0.1:18081", Mode::Only, "127.0.0.1:1")
                .await
                .unwrap(),
            "http://127.0.0.1:18081"
        );
        assert_eq!(
            dial_with("http://node.example:18081", Mode::On, "127.0.0.1:1")
                .await
                .unwrap(),
            "http://node.example:18081"
        );
    }

    #[tokio::test]
    async fn a_dead_proxy_is_named_at_dial_time() {
        // Bind then drop, so the port is almost certainly closed.
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let err = dial_with(
            "http://dead-proxy-test.onion:18081",
            Mode::On,
            &format!("127.0.0.1:{}", addr.port()),
        )
        .await
        .expect_err("no proxy");
        assert!(err.contains("is tor running?"), "{err}");
        // The UI keys its "tor not running" hint off this, not the prose.
        assert!(proxy_missing(&err), "{err}");
        // An onion that answered with a refuse through a live proxy is a
        // different failure and must not be blamed on Tor.
        assert!(!proxy_missing("socks: connection refused"));
    }

    /// The shape of Tor's SOCKS listener: no-auth greeting, CONNECT by
    /// name, then raw bytes. Records what it was asked to reach.
    async fn fake_socks(target: String, seen: tokio::sync::mpsc::Sender<(String, u16)>) -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut client, _)) = listener.accept().await else {
                    return;
                };
                let target = target.clone();
                let seen = seen.clone();
                tokio::spawn(async move {
                    let mut greeting = [0u8; 3];
                    client.read_exact(&mut greeting).await.ok()?;
                    client.write_all(&[5, 0]).await.ok()?;
                    let mut head = [0u8; 5];
                    client.read_exact(&mut head).await.ok()?;
                    assert_eq!(&head[..4], &[5, 1, 0, 3]);
                    let mut name = vec![0u8; usize::from(head[4])];
                    client.read_exact(&mut name).await.ok()?;
                    let mut port = [0u8; 2];
                    client.read_exact(&mut port).await.ok()?;
                    let port = u16::from_be_bytes(port);
                    seen.send((String::from_utf8_lossy(&name).to_string(), port))
                        .await
                        .ok()?;
                    let mut upstream = TcpStream::connect(&target).await.ok()?;
                    client
                        .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
                        .await
                        .ok()?;
                    tokio::io::copy_bidirectional(&mut client, &mut upstream)
                        .await
                        .ok()
                });
            }
        });
        format!("127.0.0.1:{}", addr.port())
    }

    #[tokio::test]
    async fn bridge_tunnels_an_onion_url_through_socks() {
        // The "onion" behind the proxy is a local echo server.
        let echo = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let echo_addr = echo.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = echo.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 4];
                    if s.read_exact(&mut buf).await.is_ok() {
                        let _ = s.write_all(&buf).await;
                    }
                });
            }
        });

        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let proxy = fake_socks(echo_addr.to_string(), tx).await;
        // A distinct name so this test does not reuse a production bridge.
        let base = dial_with("http://bridge-test.onion:18081", Mode::On, &proxy)
            .await
            .expect("bridge");
        assert!(base.starts_with("http://127.0.0.1:"), "{base}");
        let addr = base.trim_start_matches("http://");

        let mut conn = TcpStream::connect(addr).await.unwrap();
        conn.write_all(b"ping").await.unwrap();
        let mut got = [0u8; 4];
        conn.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"ping");

        let (host, port) = rx.try_recv().expect("socks saw the destination");
        assert_eq!(host, "bridge-test.onion");
        assert_eq!(port, 18081);
    }

    #[tokio::test]
    async fn unreachable_proxy_fails_the_connection_not_the_caller() {
        // Bind then drop, so the port is almost certainly closed.
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let err = socks_connect(&format!("127.0.0.1:{}", addr.port()), "abc.onion", 18081)
            .await
            .expect_err("no proxy");
        assert!(err.contains("tor socks"), "{err}");
    }
}
