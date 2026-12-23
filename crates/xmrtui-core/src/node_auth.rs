//! Daemon RPC credentials.
//!
//! A node started with `--rpc-login user:pass` answers 401 to everything
//! that does not carry the pair, and a node behind a reverse proxy usually
//! asks with Basic instead of Digest. Both are handled here so every
//! request the app makes — the wallet transport's own calls included —
//! can talk to a locked node.
//!
//! The password may be typed once, in the URL (`/connect
//! http://user:pass@host:18081`), in the Add node card, or handed in
//! `XMRTUI_DAEMON_LOGIN`. It is stripped from the URL before the URL is
//! shown, saved or logged, and the pair is kept per `host:port` in
//! `~/.xmrtui/node-auth` (mode 0600) so a saved node reconnects without
//! asking again. The URL is the only thing the rest of the app ever sees.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine as _;
use rand_core::{OsRng, RngCore as _};
use serde_json::Value;
use zeroize::{Zeroize as _, Zeroizing};

/// Shown whenever a node refuses a request without a login.
pub const HINT: &str = "node wants a login — /connect http://user:pass@host:port";

/// A node's username and password, zeroized when dropped.
///
/// Deliberately not `Debug`: the one place a password could leak is a
/// `{:?}` in a log line, and this type cannot be formatted that way.
#[derive(Clone)]
pub struct Credentials {
    /// Normalized `host:port` these belong to.
    host: String,
    user: Zeroizing<String>,
    pass: Zeroizing<String>,
}

impl Credentials {
    fn new(host: String, user: String, pass: String) -> Self {
        Self {
            host,
            user: Zeroizing::new(user),
            pass: Zeroizing::new(pass),
        }
    }

    pub fn user(&self) -> &str {
        &self.user
    }

    pub fn pass(&self) -> &str {
        &self.pass
    }

    pub fn host(&self) -> &str {
        &self.host
    }
}

/// Challenges seen so far, keyed by `host:port`: the raw
/// `WWW-Authenticate` value and a nonce counter.
///
/// A nonce is per server, not per socket, so one cache serves the wallet
/// transport, the raw requests and every lane. A 401 replaces the entry,
/// which is how an expired nonce (`stale`) is recovered from.
static CHALLENGES: Mutex<Option<HashMap<String, (String, u64)>>> = Mutex::new(None);

fn challenges() -> std::sync::MutexGuard<'static, Option<HashMap<String, (String, u64)>>> {
    CHALLENGES.lock().unwrap_or_else(|e| e.into_inner())
}

fn remember_challenge(host: &str, header: &str) {
    let mut guard = challenges();
    guard
        .get_or_insert_with(HashMap::new)
        .insert(host.to_string(), (header.to_string(), 0));
}

impl Credentials {
    /// The `Authorization` value for one request, when a challenge is known.
    ///
    /// Basic is answered from the stored pair. Digest is recomputed for
    /// every request with a fresh OS-random `cnonce`.
    fn authorization(&self, path: &str) -> Option<Zeroizing<String>> {
        let mut guard = challenges();
        let (header, count) = guard.as_mut()?.get_mut(&self.host)?;
        *count = count.wrapping_add(1);
        if header
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("basic")
        {
            let pair = Zeroizing::new(format!("{}:{}", self.user.as_str(), self.pass.as_str()));
            let token =
                Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(pair.as_bytes()));
            return Some(Zeroizing::new(format!("Basic {}", token.as_str())));
        }
        let mut challenge = digest_auth::parse(header).ok()?;
        let mut context = digest_auth::AuthContext::new_post::<_, _, _, &[u8]>(
            self.user.as_str(),
            self.pass.as_str(),
            path.to_string(),
            None,
        );
        let mut cnonce_bytes = [0u8; 16];
        OsRng.fill_bytes(&mut cnonce_bytes);
        context.set_custom_cnonce(hex::encode(cnonce_bytes));
        challenge
            .respond(&context)
            .ok()
            .map(|answer| Zeroizing::new(answer.to_header_string()))
    }
}

/// The `host:port` a URL points at, lowercased, with any userinfo removed.
///
/// Used as the key for the credential store and the challenge cache, so it
/// must not change between the typed URL and the saved one.
pub fn host_port(url: &str) -> Option<String> {
    crate::tor::parse_authority(url).map(|host| host.to_ascii_lowercase())
}

/// Split `user:pass@` out of a daemon URL.
///
/// The password may contain `:` and `@` (the last `@` in the authority is
/// the separator); `%40` and friends are decoded, since a `/` in a
/// password cannot be typed raw.
pub fn split(url: &str) -> (String, Option<Credentials>) {
    let url = url.trim();
    let start = url.find("://").map(|i| i + 3).unwrap_or(0);
    let end = url[start..]
        .find(['/', '?', '#'])
        .map(|i| start + i)
        .unwrap_or(url.len());
    let authority = &url[start..end];
    let Some((userinfo, host)) = authority.rsplit_once('@') else {
        return (url.to_string(), None);
    };
    let (user, pass) = userinfo.split_once(':').unwrap_or((userinfo, ""));
    let clean = format!("{}{}{}", &url[..start], host, &url[end..]);
    let user = percent_decode(user);
    if user.is_empty() {
        // Still hand back the cleaned URL: an empty username is not a
        // login, but whatever followed the `@` must not stay in it.
        return (clean, None);
    }
    let decoded_pass = percent_decode(pass);
    let creds = Credentials {
        host: host.to_ascii_lowercase(),
        user,
        pass: decoded_pass,
    };
    (clean, Some(creds))
}

fn percent_decode(s: &str) -> Zeroizing<String> {
    let bytes = s.as_bytes();
    let mut out = Zeroizing::new(Vec::with_capacity(bytes.len()));
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push(high * 16 + low);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    Zeroizing::new(String::from_utf8_lossy(&out).into_owned())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// `XMRTUI_DAEMON_LOGIN=user:pass`, the headless way in.
pub fn login_from_env() -> Option<Credentials> {
    let raw = Zeroizing::new(std::env::var("XMRTUI_DAEMON_LOGIN").ok()?);
    let trimmed = raw.trim();
    let (user, pass) = trimmed.split_once(':')?;
    if user.is_empty() {
        return None;
    }
    Some(Credentials::new(
        String::new(),
        user.to_string(),
        pass.to_string(),
    ))
}

fn store_path() -> Option<PathBuf> {
    let home = crate::home_dir()?;
    Some(home.join(".xmrtui").join("node-auth"))
}

struct SecretStore(BTreeMap<String, (String, String)>);

impl SecretStore {
    #[cfg(test)]
    fn new() -> Self {
        Self(BTreeMap::new())
    }
}

impl Drop for SecretStore {
    fn drop(&mut self) {
        for (user, pass) in self.0.values_mut() {
            user.zeroize();
            pass.zeroize();
        }
    }
}

fn read_at(path: &Path) -> SecretStore {
    let map = std::fs::read_to_string(path)
        .ok()
        .map(Zeroizing::new)
        .and_then(|text| serde_json::from_str::<BTreeMap<String, (String, String)>>(&text).ok())
        .unwrap_or_default();
    SecretStore(map)
}

fn write_at(path: &Path, store: &SecretStore) {
    let Ok(text) = serde_json::to_string_pretty(&store.0).map(Zeroizing::new) else {
        return;
    };
    let _ = crate::write_atomic(path, text.as_bytes(), true);
}

/// Persist a pair for `host:port`.
fn remember_to(path: &Path, creds: &Credentials) {
    if creds.host.is_empty() {
        return;
    }
    let mut store = read_at(path);
    if store
        .0
        .get(&creds.host)
        .is_some_and(|(u, p)| u == creds.user.as_str() && p == creds.pass.as_str())
    {
        return;
    }
    let pair = (
        creds.user.as_str().to_string(),
        creds.pass.as_str().to_string(),
    );
    store.0.insert(creds.host.clone(), pair);
    write_at(path, &store);
}

fn lookup_to(url: &str, store: Option<&Path>) -> Option<Credentials> {
    let host = host_port(url)?;
    let path = store?;
    let store = read_at(path);
    let (user, pass) = store.0.get(&host)?;
    Some(Credentials::new(host, user.clone(), pass.clone()))
}

/// Stored pair for the `host:port` of `url`, if any.
pub fn lookup(url: &str) -> Option<Credentials> {
    lookup_to(url, store_path().as_deref())
}

fn adopt_to(url: &str, store: Option<&Path>) -> String {
    let (clean, creds) = split(url);
    let creds = creds.or_else(|| {
        let host = host_port(&clean)?;
        // A stored pair already belongs to this node. `adopt` runs on
        // every dial and lookup, so falling back to the environment again
        // would overwrite an explicit login typed for this host.
        if lookup_to(&clean, store).is_some() {
            return None;
        }
        let mut from_env = login_from_env()?;
        from_env.host = host;
        Some(from_env)
    });
    if let (Some(creds), Some(path)) = (creds, store) {
        remember_to(path, &creds);
    }
    clean
}

/// Strip and save any credentials in `url`, and apply
/// `XMRTUI_DAEMON_LOGIN` when it is set and the host has no stored pair.
///
/// Returns the URL to use from here on: never with a password in it.
pub fn adopt(url: &str) -> String {
    adopt_to(url, store_path().as_deref())
}

fn adopt_login_to(url: &str, user: &str, pass: &str, store: Option<&Path>) -> String {
    let user = user.trim();
    if user.is_empty() {
        // No username typed: keep a login embedded in the URL (or the
        // environment fallback), so the fields stay optional.
        return adopt_to(url, store);
    }
    let (clean, _) = split(url);
    if let (Some(host), Some(path)) = (host_port(&clean), store) {
        remember_to(
            path,
            &Credentials::new(host, user.to_string(), pass.to_string()),
        );
    }
    clean
}

/// Adopt an explicit username/password typed beside a URL, over any
/// credentials embedded in that URL. An empty username keeps the URL's
/// own login (or the environment fallback) as [`adopt`] does.
///
/// Returns the clean URL: never with a password in it.
pub fn adopt_login(url: &str, user: &str, pass: &str) -> String {
    adopt_login_to(url, user, pass, store_path().as_deref())
}

/// Where the socket actually goes (an onion is a loopback bridge) plus the
/// credentials that belong to the original address.
///
/// The lookup happens before the dial on purpose: `tor::dial` hands back
/// `http://127.0.0.1:<port>` for a `.onion`, and a credential file keyed
/// by that bridge would be a new entry per session.
#[derive(Clone)]
pub struct Endpoint {
    base: String,
    dialed: String,
    creds: Option<Credentials>,
    client: reqwest::Client,
}

/// Resolve `url` into a dialed endpoint, applying any login it carries.
pub async fn endpoint(url: &str) -> Result<Endpoint, String> {
    let base = adopt(url);
    let creds = lookup(&base);
    let dialed = crate::tor::dial(&base).await?;
    let client = http_client_for(&base, crate::tor::mode())?;
    Ok(Endpoint {
        base,
        dialed,
        creds,
        client,
    })
}

impl Endpoint {
    /// The credential-free URL this endpoint was made from.
    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn has_login(&self) -> bool {
        self.creds.is_some()
    }

    /// The dialed address with `path` appended.
    pub fn url(&self, path: &str) -> String {
        format!(
            "{}/{}",
            self.dialed.trim_end_matches('/'),
            path.trim_start_matches('/')
        )
    }

    /// One JSON POST, answering a 401 challenge once.
    ///
    /// A request is sent bare first so the node can name its scheme; the
    /// challenge is cached, so only the first call per nonce pays for the
    /// extra round trip. A second 401 is a bad password, not a nonce.
    pub async fn post_json(&self, path: &str, body: &Value) -> Result<Value, String> {
        let url = self.url(path);
        let mut attempt = 0u8;
        loop {
            attempt += 1;
            let mut request = self.client.post(&url).json(body);
            if let Some(creds) = &self.creds {
                if let Some(header) =
                    creds.authorization(&format!("/{}", path.trim_start_matches('/')))
                {
                    request = request.header(reqwest::header::AUTHORIZATION, header.as_str());
                }
            }
            let response = request.send().await.map_err(|e| format!("{path}: {e}"))?;
            let status = response.status();
            if status == reqwest::StatusCode::UNAUTHORIZED {
                if self.creds.is_some() && attempt == 1 {
                    if let Some(header) = response
                        .headers()
                        .get("www-authenticate")
                        .and_then(|h| h.to_str().ok())
                    {
                        if let Some(creds) = &self.creds {
                            remember_challenge(&creds.host, header);
                        }
                        continue;
                    }
                }
                return Err(format!("{path}: 401 — {HINT}"));
            }
            if !status.is_success() {
                // Daemons answer refusals with plain text or an empty body
                // (cuprated's bare HTTP 500) — keep the status and a
                // snippet so the pane/debug line says what actually
                // happened instead of a generic string.
                let bytes = crate::read_body_limited(response, crate::MAX_HTTP_BODY_RPC)
                    .await
                    .map_err(|e| format!("{path}: {e}"))?;
                let snippet = crate::sanitize_error_snippet(&String::from_utf8_lossy(&bytes), 200);
                return Err(if snippet.is_empty() {
                    format!("{path}: HTTP {status} (empty body)")
                } else {
                    format!("{path}: HTTP {status}: {snippet}")
                });
            }
            let bytes = crate::read_body_limited(response, crate::MAX_HTTP_BODY_RPC)
                .await
                .map_err(|e| format!("{path}: {e}"))?;
            return serde_json::from_slice(&bytes).map_err(|e| format!("{path}: {e}"));
        }
    }
}

/// Prove a stored login works before the transport is built.
///
/// The transport answers a 401 with the body as-is, and a plain-text body
/// would look like a node that does not support batches rather than a bad
/// password. One small authenticated call turns that into a clear error.
pub async fn verify(url: &str) -> Result<(), String> {
    let ep = endpoint(url).await?;
    if !ep.has_login() {
        return Ok(());
    }
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": "0",
        "method": "get_height",
        "params": {},
    });
    ep.post_json("json_rpc", &body).await.map(|_| ())
}

/// Build the HTTP client for a daemon URL.
///
/// Only `.onion` targets or `Mode::Only` attach the Tor SOCKS proxy; in
/// `Mode::On`, clearnet daemons talk directly so they do not fail when Tor is
/// stopped. Loopback URLs always bypass the proxy via `no_proxy`.
fn http_client_for(url: &str, mode: crate::tor::Mode) -> Result<reqwest::Client, String> {
    let base = crate::tor::client_builder().timeout(std::time::Duration::from_secs(20));
    let use_proxy = crate::tor::is_onion(url) || mode == crate::tor::Mode::Only;
    let builder = if use_proxy {
        crate::tor::proxy_builder_result(base)?
    } else {
        base
    };
    builder.build().map_err(|e| format!("http: {e}"))
}

#[cfg(test)]
pub(crate) fn http_client() -> Result<reqwest::Client, String> {
    http_client_for("http://127.0.0.1:18081", crate::tor::mode())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_takes_user_and_password_out() {
        let (url, creds) = split("http://alice:s3cret@node.example:18081");
        assert_eq!(url, "http://node.example:18081");
        let creds = creds.unwrap();
        assert_eq!(creds.user(), "alice");
        assert_eq!(creds.pass(), "s3cret");
        assert_eq!(creds.host(), "node.example:18081");
    }

    #[test]
    fn split_keeps_colons_and_at_signs_in_the_password() {
        let (_, creds) = split("http://alice:p:a@ss@node:18081");
        let creds = creds.unwrap();
        assert_eq!(creds.user(), "alice");
        assert_eq!(creds.pass(), "p:a@ss");
    }

    #[test]
    fn split_decodes_percent_escapes() {
        let (_, creds) = split("http://alice:p%40ss%2Fword@node:18081");
        assert_eq!(creds.unwrap().pass(), "p@ss/word");
    }

    #[test]
    fn split_strips_userinfo_without_a_username() {
        let (url, creds) = split("http://:pass@node:18081");
        assert_eq!(url, "http://node:18081");
        assert!(creds.is_none());
    }

    #[test]
    fn split_leaves_a_plain_url_alone() {
        let (url, creds) = split("http://127.0.0.1:18081");
        assert_eq!(url, "http://127.0.0.1:18081");
        assert!(creds.is_none());
    }

    #[test]
    fn split_handles_an_onion() {
        let (url, creds) = split("http://abc.onion:18081");
        assert_eq!(url, "http://abc.onion:18081");
        assert!(creds.is_none());
    }

    #[test]
    fn host_port_drops_userinfo_and_normalizes() {
        assert_eq!(
            host_port("http://Alice:pass@Node.Example:18081/json_rpc").unwrap(),
            "node.example:18081"
        );
        assert_eq!(
            host_port("http://Alice:pass@Node.Example:18081?foo=bar").unwrap(),
            "node.example:18081"
        );
        assert_eq!(
            host_port("http://Alice:pass@Node.Example:18081#frag").unwrap(),
            "node.example:18081"
        );
        assert_eq!(host_port("127.0.0.1:18081").unwrap(), "127.0.0.1:18081");
    }

    #[test]
    fn digest_cnonce_is_random_per_request() {
        let host = "cnonce-test.example:18081";
        remember_challenge(
            host,
            r#"Digest realm="xmrtui", qop="auth", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", algorithm=MD5"#,
        );
        let creds = Credentials::new(host.to_string(), "alice".into(), "s3cret".into());
        let h1 = creds.authorization("/json_rpc").unwrap();
        let h2 = creds.authorization("/json_rpc").unwrap();
        assert_ne!(h1.as_str(), h2.as_str(), "cnonce must vary across requests");
        // Verify 16-byte (32 hex char) cnonce.
        let extract_cnonce = |h: &str| {
            h.split("cnonce=\"")
                .nth(1)
                .and_then(|s| s.split('"').next())
                .map(str::to_string)
        };
        let c1 = extract_cnonce(&h1).expect("cnonce present");
        let c2 = extract_cnonce(&h2).expect("cnonce present");
        assert_eq!(c1.len(), 32);
        assert_eq!(c2.len(), 32);
        assert_ne!(c1, c2);
    }

    #[test]
    fn clearnet_client_in_mode_on_does_not_attach_tor_proxy() {
        // Even if Tor is in Mode::On, clearnet daemons must get a direct client
        // rather than failing when Tor is stopped or misconfigured.
        let client = http_client_for("http://node.example:18081", crate::tor::Mode::On);
        assert!(client.is_ok());
    }

    #[test]
    fn adopt_login_overrides_url_credentials_and_stores_the_pair() {
        let dir = std::env::temp_dir().join(format!("xmrtui-auth-login-{}", std::process::id()));
        let path = dir.join("node-auth");
        let clean = adopt_login_to(
            "http://old:urlpass@Node.Example:18081",
            " alice ",
            "s3cret",
            Some(&path),
        );
        assert_eq!(clean, "http://Node.Example:18081");
        let store = read_at(&path);
        assert_eq!(
            store.0.get("node.example:18081"),
            Some(&("alice".to_string(), "s3cret".to_string()))
        );

        // Empty login fields keep the URL's own credentials and store them.
        let clean = adopt_login_to("http://bob:pw@other.example:18081", "", "", Some(&path));
        assert_eq!(clean, "http://other.example:18081");
        let store = read_at(&path);
        assert_eq!(
            store.0.get("other.example:18081"),
            Some(&("bob".to_string(), "pw".to_string()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_roundtrip_is_owner_only() {
        let dir = std::env::temp_dir().join(format!("xmrtui-auth-{}", std::process::id()));
        let path = dir.join("node-auth");
        let mut store = SecretStore::new();
        store.0.insert(
            "127.0.0.1:18081".to_string(),
            ("alice".to_string(), "s3cret".to_string()),
        );
        write_at(&path, &store);
        let back = read_at(&path);
        assert_eq!(
            back.0.get("127.0.0.1:18081"),
            Some(&("alice".to_string(), "s3cret".to_string()))
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A one-shot HTTP server that answers 401 with `challenge` until the
    /// request carries an `Authorization` header, then 200.
    async fn mock_daemon(challenge: &'static str) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 8192];
                let Ok(n) = socket.read(&mut buf).await else {
                    continue;
                };
                let request = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let answer = if request.contains("\r\nauthorization:") {
                    let body = r#"{"jsonrpc":"2.0","id":"0","result":{"height":7}}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    format!(
                        "HTTP/1.1 401 Unauthorized\r\nwww-authenticate: {challenge}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                    )
                };
                let _ = socket.write_all(answer.as_bytes()).await;
            }
        });
        format!("http://{addr}")
    }

    async fn ask(url: &str, user: &str, pass: &str) -> Result<Value, String> {
        let host = host_port(url).unwrap();
        let ep = Endpoint {
            base: url.to_string(),
            dialed: url.to_string(),
            creds: Some(Credentials::new(host, user.to_string(), pass.to_string())),
            client: http_client()?,
        };
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": "0",
            "method": "get_height",
            "params": {},
        });
        ep.post_json("json_rpc", &body).await
    }

    #[tokio::test]
    async fn digest_challenge_is_answered() {
        let url = mock_daemon(
            r#"Digest realm="xmrtui", qop="auth", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", algorithm=MD5"#,
        )
        .await;
        let res = ask(&url, "alice", "s3cret").await.unwrap();
        assert_eq!(
            res.pointer("/result/height").and_then(Value::as_u64),
            Some(7)
        );
    }

    #[tokio::test]
    async fn basic_challenge_is_answered() {
        let url = mock_daemon(r#"Basic realm="xmrtui""#).await;
        let res = ask(&url, "alice", "s3cret").await.unwrap();
        assert_eq!(
            res.pointer("/result/height").and_then(Value::as_u64),
            Some(7)
        );
    }

    #[tokio::test]
    async fn a_second_401_is_reported_as_a_login_problem() {
        // The challenge is cached after the first 401; a server that keeps
        // refusing (wrong password) must not loop.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
                let mut buf = vec![0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let answer = "HTTP/1.1 401 Unauthorized\r\nwww-authenticate: Basic realm=\"x\"\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                let _ = socket.write_all(answer.as_bytes()).await;
            }
        });
        let err = ask(&format!("http://{addr}"), "alice", "wrong")
            .await
            .unwrap_err();
        assert!(err.contains("401"), "{err}");
        assert!(err.contains(HINT), "{err}");
    }
}
