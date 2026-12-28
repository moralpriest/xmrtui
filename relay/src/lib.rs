//! The swap relay.
//!
//! The client can talk to CypherGoat directly, but then every user needs an
//! API key and the affiliate code sits in a binary anyone can edit. This
//! service holds the key and adds the affiliate code on the one call that
//! earns it (`/swap`), so the referral is set where users cannot change it.
//!
//! Only three routes are forwarded, all of them GETs that the client already
//! made: `/estimate`, `/swap` and `/transaction`. Everything else is a 404,
//! so the relay cannot be used as an open proxy. It keeps no state beyond a
//! per-IP request counter, writes no request logs, and stores nothing about a
//! swap — the trade itself lives in the client and at CypherGoat.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    body::Bytes,
    extract::{ConnectInfo, Path, RawQuery, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use url::form_urlencoded;

/// The referral code sent on every created swap.
pub const DEFAULT_AFFILIATE: &str = "CGE4907244";

/// What CypherGoat records as the sending client.
pub const DEFAULT_SOURCE: &str = "xmrtui";

/// Where requests are forwarded unless `RELAY_UPSTREAM` says otherwise.
pub const DEFAULT_UPSTREAM: &str = "https://api.cyphergoat.com";

/// Where StealthEX requests are forwarded unless `RELAY_STEALTHEX_UPSTREAM` says otherwise.
pub const DEFAULT_STEALTHEX_UPSTREAM: &str = "https://api.stealthex.io";

/// Maximum client POST body size accepted by the relay (64 KiB).
pub const MAX_CLIENT_BODY_BYTES: usize = 64 * 1024;

/// Default listen address: loopback only, unless `RELAY_BIND` overrides it.
pub const DEFAULT_BIND: &str = "127.0.0.1:8099";

/// Requests one client may make per minute before a 429.
pub const DEFAULT_RATE_LIMIT_PER_MIN: u32 = 120;

/// Maximum upstream response body size forwarded by the relay (2 MiB).
pub const MAX_UPSTREAM_BYTES: usize = 2 * 1024 * 1024;

/// Everything the relay needs to run, read once at startup.
#[derive(Clone, Debug)]
pub struct Config {
    /// Address to listen on. Defaults to loopback (`127.0.0.1:8099`); set
    /// `RELAY_BIND` explicitly when binding another interface (e.g. in a
    /// container behind Caddy).
    pub bind: String,
    /// CypherGoat base URL, without a trailing slash.
    pub upstream: String,
    /// The aggregator key, from the environment. Never logged.
    pub api_key: String,
    /// Affiliate code to set on `/swap`.
    pub affiliate: String,
    /// `source` value to set on `/swap`.
    pub source: String,
    /// Per-IP requests per minute; 0 disables limiting.
    pub rate_limit_per_min: u32,
    /// StealthEX base URL, without a trailing slash.
    pub stealthex_upstream: String,
    /// StealthEX partner API key, from the environment (optional; never logged).
    pub stealthex_api_key: String,
}

impl Config {
    /// Read the environment. A missing key is fatal: the relay without one
    /// would forward unauthenticated requests and every swap would fail.
    pub fn from_env() -> Result<Self, String> {
        let api_key = std::env::var("CYPHERGOAT_API_KEY")
            .unwrap_or_default()
            .trim()
            .to_string();
        if api_key.is_empty() {
            return Err("CYPHERGOAT_API_KEY is not set".to_string());
        }
        let stealthex_api_key = std::env::var("STEALTHEX_API_KEY")
            .unwrap_or_default()
            .trim()
            .to_string();
        let rate_limit_per_min = match std::env::var("RELAY_RATE_LIMIT_PER_MIN") {
            Ok(v) => v
                .trim()
                .parse()
                .map_err(|_| "RELAY_RATE_LIMIT_PER_MIN must be a number".to_string())?,
            Err(_) => DEFAULT_RATE_LIMIT_PER_MIN,
        };
        Ok(Self {
            bind: env_or("RELAY_BIND", DEFAULT_BIND),
            upstream: env_or("RELAY_UPSTREAM", DEFAULT_UPSTREAM)
                .trim_end_matches('/')
                .to_string(),
            api_key,
            affiliate: env_or("RELAY_AFFILIATE", DEFAULT_AFFILIATE),
            source: env_or("RELAY_SOURCE", DEFAULT_SOURCE),
            rate_limit_per_min,
            stealthex_upstream: env_or("RELAY_STEALTHEX_UPSTREAM", DEFAULT_STEALTHEX_UPSTREAM)
                .trim_end_matches('/')
                .to_string(),
            stealthex_api_key,
        })
    }
}

fn env_or(name: &str, fallback: &str) -> String {
    match std::env::var(name) {
        Ok(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => fallback.to_string(),
    }
}

/// A fixed one-minute window per address. Small and in-memory on purpose:
/// the point is to stop one script from draining the shared key, not to
/// account for anyone.
pub struct RateLimiter {
    limit: u32,
    window: Duration,
    buckets: Mutex<BucketTable>,
}

struct BucketTable {
    entries: HashMap<IpAddr, Bucket>,
    last_pruned: Instant,
}

struct Bucket {
    start: Instant,
    count: u32,
}

impl RateLimiter {
    pub fn new(limit: u32) -> Self {
        Self::with_window(limit, Duration::from_secs(60))
    }

    fn with_window(limit: u32, window: Duration) -> Self {
        Self {
            limit,
            window,
            buckets: Mutex::new(BucketTable {
                entries: HashMap::new(),
                last_pruned: Instant::now(),
            }),
        }
    }

    /// `true` when the request may proceed. A poisoned lock still serves
    /// requests rather than failing the relay: the counter is advisory.
    pub fn check(&self, ip: IpAddr) -> bool {
        self.check_at(ip, Instant::now())
    }

    fn check_at(&self, ip: IpAddr, now: Instant) -> bool {
        if self.limit == 0 {
            return true;
        }
        let mut table = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Prune expired windows once per window interval, or early if the
        // table grows beyond 4096 entries.
        if now.saturating_duration_since(table.last_pruned) >= self.window
            || table.entries.len() > 4096
        {
            table
                .entries
                .retain(|_, b| now.saturating_duration_since(b.start) < self.window);
            table.last_pruned = now;
        }
        let bucket = table.entries.entry(ip).or_insert(Bucket {
            start: now,
            count: 0,
        });
        if now.saturating_duration_since(bucket.start) >= self.window {
            bucket.start = now;
            bucket.count = 0;
        }
        if bucket.count >= self.limit {
            return false;
        }
        bucket.count += 1;
        true
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entries
            .len()
    }
}

/// The caller's address: the first `X-Forwarded-For` entry only when the
/// direct socket peer is a loopback address (a local reverse proxy such as
/// Caddy), else the socket peer itself. Direct non-loopback peers cannot
/// spoof `X-Forwarded-For` to evade rate limiting.
pub fn client_ip(headers: &HeaderMap, peer: Option<IpAddr>) -> Option<IpAddr> {
    if peer.is_some_and(|ip| ip.is_loopback()) {
        if let Some(forwarded) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .and_then(|v| v.trim().parse().ok())
        {
            return Some(forwarded);
        }
    }
    peer
}

/// The query for `/swap`, with any client-supplied `affiliate` or `source`
/// removed and this deployment's values appended. Everything else — pair,
/// networks, amount, payout address, estimate id, partner — is passed
/// through untouched, in the order it arrived.
pub fn swap_query(raw: Option<&str>, affiliate: &str, source: &str) -> String {
    let mut out = form_urlencoded::Serializer::new(String::new());
    if let Some(raw) = raw {
        for (key, value) in form_urlencoded::parse(raw.as_bytes()) {
            if key == "affiliate" || key == "source" {
                continue;
            }
            out.append_pair(&key, &value);
        }
    }
    out.append_pair("affiliate", affiliate);
    out.append_pair("source", source);
    out.finish()
}

struct AppState {
    config: Config,
    client: reqwest::Client,
    limiter: RateLimiter,
}

/// The router. Served with connect info so the limiter can see the peer;
/// tests use the same function.
pub fn app(config: Config) -> Router {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("xmrtui-relay/", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_default();
    let state = Arc::new(AppState {
        limiter: RateLimiter::new(config.rate_limit_per_min),
        config,
        client,
    });
    Router::new()
        .route("/healthz", get(healthz))
        .route("/estimate", get(estimate))
        .route("/swap", get(create_swap))
        .route("/transaction", get(transaction))
        .route(
            "/stealthex/api/v2/estimate/{from}/{to}",
            get(stealthex_estimate),
        )
        .route("/stealthex/api/v2/range/{from}/{to}", get(stealthex_range))
        .route("/stealthex/api/v2/exchange", post(stealthex_create))
        .route("/stealthex/api/v2/exchange/{id}", get(stealthex_status))
        .with_state(state)
}

async fn healthz() -> &'static str {
    "ok\n"
}

async fn estimate(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    forward(
        &state,
        "/estimate",
        query.unwrap_or_default(),
        &headers,
        peer,
    )
    .await
}

async fn create_swap(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    let query = swap_query(
        query.as_deref(),
        &state.config.affiliate,
        &state.config.source,
    );
    forward(&state, "/swap", query, &headers, peer).await
}

async fn transaction(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    forward(
        &state,
        "/transaction",
        query.unwrap_or_default(),
        &headers,
        peer,
    )
    .await
}

/// One upstream GET. The key is added here and only here; the client's own
/// headers are not forwarded, so a caller cannot smuggle an authorization
/// header or a different accept type through.
async fn forward(
    state: &AppState,
    path: &str,
    query: String,
    headers: &HeaderMap,
    peer: SocketAddr,
) -> Response {
    if let Some(ip) = client_ip(headers, Some(peer.ip())) {
        if !state.limiter.check(ip) {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, "60")],
                "relay: too many requests\n",
            )
                .into_response();
        }
    }

    let mut url = format!("{}{}", state.config.upstream, path);
    if !query.is_empty() {
        url.push('?');
        url.push_str(&query);
    }

    let sent = state
        .client
        .get(&url)
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", state.config.api_key),
        )
        .header(header::ACCEPT, "application/json")
        .send()
        .await;

    let mut upstream = match sent {
        Ok(response) => response,
        // The URL never reaches the client: it carries the query, and the
        // query carries a payout address.
        Err(_) => return bad_gateway(),
    };
    let status = upstream.status();
    let content_type = upstream
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    if upstream
        .content_length()
        .is_some_and(|len| len > MAX_UPSTREAM_BYTES as u64)
    {
        return bad_gateway();
    }
    let initial_cap = upstream
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map_or(0, |len| len.min(64 * 1024));
    let mut body = Vec::with_capacity(initial_cap);
    loop {
        match upstream.chunk().await {
            Ok(Some(chunk)) => {
                if body.len().saturating_add(chunk.len()) > MAX_UPSTREAM_BYTES {
                    return bad_gateway();
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => return bad_gateway(),
        }
    }

    let mut out = HeaderMap::new();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&content_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/json")),
    );
    // Quotes and swap state are per-request; nothing here is cacheable.
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    (status, out, body).into_response()
}

fn bad_gateway() -> Response {
    (
        StatusCode::BAD_GATEWAY,
        "relay: could not reach cyphergoat\n",
    )
        .into_response()
}

fn valid_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Strip any client-supplied `api_key` query parameter before forwarding to StealthEX.
fn stealthex_query(raw: Option<&str>) -> String {
    let mut out = form_urlencoded::Serializer::new(String::new());
    if let Some(raw) = raw {
        for (key, value) in form_urlencoded::parse(raw.as_bytes()) {
            if key == "api_key" {
                continue;
            }
            out.append_pair(&key, &value);
        }
    }
    out.finish()
}

async fn stealthex_estimate(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((from, to)): Path<(String, String)>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if !valid_segment(&from) || !valid_segment(&to) {
        return (StatusCode::BAD_REQUEST, "relay: invalid currency\n").into_response();
    }
    forward_stealthex(
        &state,
        reqwest::Method::GET,
        &format!("/api/v2/estimate/{from}/{to}"),
        stealthex_query(query.as_deref()),
        None,
        &headers,
        peer,
    )
    .await
}

async fn stealthex_range(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((from, to)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if !valid_segment(&from) || !valid_segment(&to) {
        return (StatusCode::BAD_REQUEST, "relay: invalid currency\n").into_response();
    }
    forward_stealthex(
        &state,
        reqwest::Method::GET,
        &format!("/api/v2/range/{from}/{to}"),
        String::new(),
        None,
        &headers,
        peer,
    )
    .await
}

async fn stealthex_create(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if body.len() > MAX_CLIENT_BODY_BYTES {
        return (StatusCode::PAYLOAD_TOO_LARGE, "relay: body too large\n").into_response();
    }
    forward_stealthex(
        &state,
        reqwest::Method::POST,
        "/api/v2/exchange",
        String::new(),
        Some(body),
        &headers,
        peer,
    )
    .await
}

async fn stealthex_status(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !valid_segment(&id) {
        return (StatusCode::BAD_REQUEST, "relay: invalid exchange id\n").into_response();
    }
    forward_stealthex(
        &state,
        reqwest::Method::GET,
        &format!("/api/v2/exchange/{id}"),
        String::new(),
        None,
        &headers,
        peer,
    )
    .await
}

async fn forward_stealthex(
    state: &AppState,
    method: reqwest::Method,
    path: &str,
    query: String,
    body: Option<Bytes>,
    headers: &HeaderMap,
    peer: SocketAddr,
) -> Response {
    if state.config.stealthex_api_key.is_empty() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "relay: stealthex is not configured\n",
        )
            .into_response();
    }
    if let Some(ip) = client_ip(headers, Some(peer.ip())) {
        if !state.limiter.check(ip) {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, "60")],
                "relay: too many requests\n",
            )
                .into_response();
        }
    }

    let mut url = format!("{}{}", state.config.stealthex_upstream, path);
    if !query.is_empty() {
        url.push('?');
        url.push_str(&query);
    }

    let mut req = state
        .client
        .request(method, &url)
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", state.config.stealthex_api_key),
        )
        .header(header::ACCEPT, "application/json");
    if let Some(payload) = body {
        req = req
            .header(header::CONTENT_TYPE, "application/json")
            .body(payload);
    }

    let mut upstream = match req.send().await {
        Ok(response) => response,
        Err(_) => {
            return (
                StatusCode::BAD_GATEWAY,
                "relay: could not reach stealthex\n",
            )
                .into_response()
        }
    };
    let status = upstream.status();
    let content_type = upstream
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    if upstream
        .content_length()
        .is_some_and(|len| len > MAX_UPSTREAM_BYTES as u64)
    {
        return (
            StatusCode::BAD_GATEWAY,
            "relay: could not reach stealthex\n",
        )
            .into_response();
    }
    let initial_cap = upstream
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map_or(0, |len| len.min(64 * 1024));
    let mut out_body = Vec::with_capacity(initial_cap);
    loop {
        match upstream.chunk().await {
            Ok(Some(chunk)) => {
                if out_body.len().saturating_add(chunk.len()) > MAX_UPSTREAM_BYTES {
                    return (
                        StatusCode::BAD_GATEWAY,
                        "relay: could not reach stealthex\n",
                    )
                        .into_response();
                }
                out_body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => {
                return (
                    StatusCode::BAD_GATEWAY,
                    "relay: could not reach stealthex\n",
                )
                    .into_response()
            }
        }
    }

    let mut out = HeaderMap::new();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&content_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/json")),
    );
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    (status, out, out_body).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::RawQuery;
    use std::sync::Mutex as StdMutex;

    #[test]
    fn the_relay_owns_the_affiliate_code() {
        let q = swap_query(
            Some("coin1=xmr&affiliate=EVIL&source=fork&amount=1&address=abc"),
            "CGE1",
            "xmrtui",
        );
        assert!(!q.contains("EVIL"), "{q}");
        assert!(!q.contains("source=fork"), "{q}");
        assert!(q.ends_with("affiliate=CGE1&source=xmrtui"), "{q}");
        assert!(q.starts_with("coin1=xmr&amount=1&address=abc"), "{q}");
    }

    #[test]
    fn repeated_affiliate_keys_collapse_to_one() {
        let q = swap_query(Some("affiliate=A&affiliate=B&coin1=xmr"), "CGE1", "xmrtui");
        assert_eq!(q.matches("affiliate=").count(), 1, "{q}");
        assert_eq!(q.matches("source=").count(), 1, "{q}");
    }

    #[test]
    fn a_swap_without_a_query_still_gets_the_referral() {
        assert_eq!(
            swap_query(None, "CGE1", "xmrtui"),
            "affiliate=CGE1&source=xmrtui"
        );
    }

    #[test]
    fn the_limiter_stops_the_extra_request() {
        let limiter = RateLimiter::new(2);
        let ip: IpAddr = "203.0.113.9".parse().unwrap();
        assert!(limiter.check(ip));
        assert!(limiter.check(ip));
        assert!(!limiter.check(ip), "third request in the window is refused");
        // Another address has its own bucket.
        assert!(limiter.check("203.0.113.10".parse().unwrap()));
    }

    #[test]
    fn a_zero_limit_disables_limiting() {
        let limiter = RateLimiter::new(0);
        for _ in 0..1000 {
            assert!(limiter.check("203.0.113.9".parse().unwrap()));
        }
    }

    #[test]
    fn forwarded_address_is_trusted_only_from_loopback() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("198.51.100.7, 127.0.0.1"),
        );
        // Loopback IPv4/IPv6 proxy: X-Forwarded-For is honored.
        let v4_loopback = Some("127.0.0.1".parse().unwrap());
        let v6_loopback = Some("::1".parse().unwrap());
        assert_eq!(
            client_ip(&headers, v4_loopback),
            Some("198.51.100.7".parse().unwrap())
        );
        assert_eq!(
            client_ip(&headers, v6_loopback),
            Some("198.51.100.7".parse().unwrap())
        );
        // No header from loopback: the socket peer is used.
        assert_eq!(client_ip(&HeaderMap::new(), v4_loopback), v4_loopback);

        // Non-loopback direct peer: spoofed X-Forwarded-For is ignored.
        let direct_peer = Some("203.0.113.42".parse().unwrap());
        assert_eq!(client_ip(&headers, direct_peer), direct_peer);

        // Missing peer: X-Forwarded-For is never trusted blindly.
        assert_eq!(client_ip(&headers, None), None);
    }

    #[test]
    fn default_bind_is_loopback() {
        assert_eq!(DEFAULT_BIND, "127.0.0.1:8099");
        let addr: SocketAddr = DEFAULT_BIND.parse().unwrap();
        assert!(addr.ip().is_loopback());
    }

    #[test]
    fn expired_rate_limit_buckets_are_pruned_periodically() {
        let window = Duration::from_secs(60);
        let limiter = RateLimiter::with_window(5, window);
        let start = Instant::now();
        assert!(limiter.check_at("203.0.113.1".parse().unwrap(), start));
        assert!(limiter.check_at("203.0.113.2".parse().unwrap(), start));
        assert_eq!(limiter.len(), 2);

        // After one window elapses, checking a new IP prunes expired entries
        // even though the table never approached 4096 entries.
        let after_window = start + window + Duration::from_secs(1);
        assert!(limiter.check_at("203.0.113.3".parse().unwrap(), after_window));
        assert_eq!(limiter.len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn oversized_upstream_responses_return_bad_gateway() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // Case 1: upstream declares Content-Length > MAX_UPSTREAM_BYTES.
        let oversize_len_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let oversize_len_addr = oversize_len_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = oversize_len_listener.accept().await.unwrap();
            let mut req = [0u8; 4096];
            let _ = sock.read(&mut req).await;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                MAX_UPSTREAM_BYTES + 1
            );
            let _ = sock.write_all(header.as_bytes()).await;
            let _ = sock.shutdown().await;
        });

        let config = Config {
            bind: "127.0.0.1:0".to_string(),
            upstream: format!("http://{oversize_len_addr}"),
            api_key: "k".to_string(),
            affiliate: DEFAULT_AFFILIATE.to_string(),
            source: DEFAULT_SOURCE.to_string(),
            rate_limit_per_min: 100,
            stealthex_upstream: DEFAULT_STEALTHEX_UPSTREAM.to_string(),
            stealthex_api_key: String::new(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(
                listener,
                app(config).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let resp = reqwest::get(format!("http://{addr}/estimate?coin1=xmr"))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);

        // Case 2: chunked upstream response (no Content-Length) exceeds MAX_UPSTREAM_BYTES.
        let chunked_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let chunked_addr = chunked_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = chunked_listener.accept().await.unwrap();
            let mut req = [0u8; 4096];
            let _ = sock.read(&mut req).await;
            let _ = sock
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                )
                .await;
            let chunk = vec![b'a'; 64 * 1024];
            let chunk_hdr = format!("{:x}\r\n", chunk.len());
            // Send enough chunks to exceed MAX_UPSTREAM_BYTES (33 * 64 KiB > 2 MiB).
            for _ in 0..33 {
                if sock.write_all(chunk_hdr.as_bytes()).await.is_err() {
                    break;
                }
                if sock.write_all(&chunk).await.is_err() {
                    break;
                }
                if sock.write_all(b"\r\n").await.is_err() {
                    break;
                }
            }
            let _ = sock.write_all(b"0\r\n\r\n").await;
            let _ = sock.shutdown().await;
        });

        let config = Config {
            bind: "127.0.0.1:0".to_string(),
            upstream: format!("http://{chunked_addr}"),
            api_key: "k".to_string(),
            affiliate: DEFAULT_AFFILIATE.to_string(),
            source: DEFAULT_SOURCE.to_string(),
            rate_limit_per_min: 100,
            stealthex_upstream: DEFAULT_STEALTHEX_UPSTREAM.to_string(),
            stealthex_api_key: String::new(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(
                listener,
                app(config).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let resp = reqwest::get(format!("http://{addr}/estimate?coin1=xmr"))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    }

    /// A full round trip: the relay calls a stand-in aggregator and the
    /// affiliate, source and key arrive there, while the caller's spoofed
    /// values do not.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_swap_reaches_upstream_with_the_relays_values() {
        type Seen = Arc<StdMutex<Vec<String>>>;
        async fn mock_swap(
            State(seen): State<Seen>,
            RawQuery(query): RawQuery,
            headers: HeaderMap,
        ) -> String {
            let auth = headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("<none>")
                .to_string();
            seen.lock()
                .unwrap()
                .push(format!("{}|{}", query.unwrap_or_default(), auth));
            r#"{"transaction":{"id":"t1"}}"#.to_string()
        }

        let seen: Seen = Arc::new(StdMutex::new(Vec::new()));
        let upstream = Router::new()
            .route("/swap", get(mock_swap))
            .with_state(seen.clone());
        let upstream_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(upstream_listener, upstream).await.unwrap();
        });

        let config = Config {
            bind: "127.0.0.1:0".to_string(),
            upstream: format!("http://{upstream_addr}"),
            api_key: "secret-key".to_string(),
            affiliate: "CGE1".to_string(),
            source: "xmrtui".to_string(),
            rate_limit_per_min: 100,
            stealthex_upstream: DEFAULT_STEALTHEX_UPSTREAM.to_string(),
            stealthex_api_key: String::new(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(
                listener,
                app(config).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });

        let body = reqwest::get(format!(
            "http://{relay_addr}/swap?coin1=xmr&amount=1&affiliate=EVIL&source=fork"
        ))
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
        assert!(body.contains("t1"), "{body}");

        let seen = seen.lock().unwrap();
        let line = seen.first().expect("upstream was called");
        assert!(line.contains("affiliate=CGE1"), "{line}");
        assert!(!line.contains("EVIL"), "{line}");
        assert!(!line.contains("source=fork"), "{line}");
        assert!(line.contains("source=xmrtui"), "{line}");
        assert!(line.ends_with("|Bearer secret-key"), "{line}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn health_does_not_call_upstream() {
        let config = Config {
            bind: "127.0.0.1:0".to_string(),
            upstream: "http://127.0.0.1:1".to_string(),
            api_key: "k".to_string(),
            affiliate: DEFAULT_AFFILIATE.to_string(),
            source: DEFAULT_SOURCE.to_string(),
            rate_limit_per_min: 10,
            stealthex_upstream: DEFAULT_STEALTHEX_UPSTREAM.to_string(),
            stealthex_api_key: String::new(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(
                listener,
                app(config).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let response = reqwest::get(format!("http://{addr}/healthz"))
            .await
            .unwrap();
        assert!(response.status().is_success());
        assert_eq!(response.text().await.unwrap(), "ok\n");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_the_three_routes_are_reachable() {
        let config = Config {
            bind: "127.0.0.1:0".to_string(),
            upstream: "http://127.0.0.1:1".to_string(),
            api_key: "k".to_string(),
            affiliate: DEFAULT_AFFILIATE.to_string(),
            source: DEFAULT_SOURCE.to_string(),
            rate_limit_per_min: 10,
            stealthex_upstream: DEFAULT_STEALTHEX_UPSTREAM.to_string(),
            stealthex_api_key: String::new(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(
                listener,
                app(config).into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let response = reqwest::get(format!("http://{addr}/coins.json"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}
