
/// Serialise orders one per line. Tabs and newlines inside a field are
/// replaced so one order can never forge a second row.
fn render_orders(orders: &[SavedOrder]) -> String {
    let clean = |s: &str| {
        s.chars()
            .map(|c| {
                if matches!(c, '\t' | '\n' | '\r') {
                    ' '
                } else {
                    c
                }
            })
            .collect::<String>()
    };
    let mut out = String::new();
    for o in orders {
        out.push_str(&format!(
            "v1\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            o.created_at,
            o.rail.name(),
            clean(&o.trade_id),
            o.status.as_str(),
            clean(&o.ticker_from),
            clean(&o.ticker_to),
            o.amount_from,
            o.amount_to
        ));
    }
    out
}

fn parse_orders(text: &str) -> Vec<SavedOrder> {
    let mut orders: Vec<SavedOrder> = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 9 || f[0] != "v1" {
            continue;
        }
        let Ok(created_at) = f[1].parse::<u64>() else {
            continue;
        };
        let Ok(rail) = parse_rail(Some(f[2])) else {
            continue;
        };
        if f[3].is_empty() {
            continue;
        }
        let Ok(amount_from) = f[7].parse::<f64>() else {
            continue;
        };
        let Ok(amount_to) = f[8].parse::<f64>() else {
            continue;
        };
        orders.push(SavedOrder {
            rail,
            rate_mode: RateMode::Floating,
            trade_id: f[3].to_string(),
            status: TradeStatus::parse(f[4]),
            ticker_from: f[5].to_string(),
            ticker_to: f[6].to_string(),
            amount_from,
            amount_to,
            created_at,
        });
    }
    orders.sort_by_key(|a| std::cmp::Reverse(a.created_at));
    orders.truncate(MAX_SAVED_ORDERS);
    orders
}

/// Add or update one order in the list: newest first, same order id
/// replaces the old row and keeps its original creation time.
pub fn upsert_saved_order(orders: &mut Vec<SavedOrder>, mut order: SavedOrder) {
    if let Some(old) = orders
        .iter_mut()
        .find(|o| o.rail == order.rail && o.trade_id == order.trade_id)
    {
        order.created_at = old.created_at;
        *old = order;
    } else {
        orders.push(order);
    }
    orders.sort_by_key(|a| std::cmp::Reverse(a.created_at));
    orders.truncate(MAX_SAVED_ORDERS);
}

/// Remove one order from an in-memory order list.
pub fn remove_saved_order_from(orders: &mut Vec<SavedOrder>, rail: Rail, trade_id: &str) -> bool {
    let before = orders.len();
    orders.retain(|o| !(o.rail == rail && o.trade_id == trade_id));
    orders.len() != before
}

/// One-time migration helper: reads any legacy plaintext `~/.xmrtui/swaps`
/// file and removes it from disk so swap metadata is no longer stored in
/// plaintext.
pub fn take_legacy_plaintext_orders() -> Vec<SavedOrder> {
    let path = swaps_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let _ = std::fs::remove_file(&path);
    if !swap_save_enabled() {
        return Vec::new();
    }
    parse_orders(&text)
}

fn upsert_order(orders: &mut Vec<SavedOrder>, order: SavedOrder) {
    upsert_saved_order(orders, order);
}

fn write_orders(path: &Path, orders: &[SavedOrder]) -> std::io::Result<()> {
    crate::write_atomic(path, render_orders(orders).as_bytes(), true)
}

/// Saved swap orders, newest first. Empty when saving is off.
pub fn load_saved_orders() -> Vec<SavedOrder> {
    if !swap_save_enabled() {
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string(swaps_path()) else {
        return Vec::new();
    };
    parse_orders(&text)
}

/// Remove one order from the saved list. A dead id the service no longer
/// knows is forgotten so it is not restored and asked about again.
pub fn remove_saved_order(rail: Rail, trade_id: &str) {
    let path = swaps_path();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let mut orders = parse_orders(&text);
    let before = orders.len();
    orders.retain(|o| !(o.rail == rail && o.trade_id == trade_id));
    if orders.len() != before {
        let _ = write_orders(&path, &orders);
    }
}

/// Whether a status error means the service does not know this order any
/// more (CypherGoat: "Transaction not found"; GhostSwap: "swap not found";
/// StealthEX: "Could not find exchange").
pub fn order_not_found(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("transaction not found")
        || m.contains("swap not found")
        || m.contains("order not found")
        || m.contains("could not find exchange")
}

/// Save or update one order. Best effort: a read-only home must not break
/// a swap that is already running. Does nothing when saving is off.
pub fn save_swap_order(order: &SavedOrder) {
    if !swap_save_enabled() || order.trade_id.trim().is_empty() {
        return;
    }
    let path = swaps_path();
    let mut orders = std::fs::read_to_string(&path)
        .map(|t| parse_orders(&t))
        .unwrap_or_default();
    upsert_order(&mut orders, order.clone());
    let _ = write_orders(&path, &orders);
}

/// `/swap` answers with `{"transaction": {…}}`; `/transaction` does too,
/// but a bare transaction object is accepted as well so a field added
/// later cannot silently parse to all-empty.
fn parse_trade(v: &Value) -> Trade {
    let t = v.get("transaction").filter(|x| x.is_object()).unwrap_or(v);
    let cgid = str_field(t, "CGID");
    let id = if cgid.is_empty() {
        str_field(t, "Id")
    } else {
        cgid
    };
    let mut status = TradeStatus::parse(&str_field(t, "Status").to_lowercase());
    if status == TradeStatus::Unknown && t.get("Done").and_then(Value::as_bool) == Some(true) {
        status = TradeStatus::Finished;
    }
    let rate_mode = match t
        .get("Fixed")
        .or_else(|| t.get("fixed"))
        .and_then(Value::as_bool)
    {
        Some(true) => RateMode::Fixed,
        _ => RateMode::Floating,
    };
    Trade {
        trade_id: id,
        status,
        deposit_addr: str_field(t, "Address"),
        deposit_memo: String::new(),
        payout_addr: String::new(),
        amount_from: num(&t["SendAmount"]),
        amount_to: num(&t["EstimateAmount"]),
        provider: str_field(t, "Provider"),
        ticker_from: str_field(t, "Coin1").to_lowercase(),
        ticker_to: str_field(t, "Coin2").to_lowercase(),
        rail: Rail::CypherGoat,
        rate_mode,
    }
}

#[derive(Clone)]
pub struct CypherGoat {
    /// Optional test-only client override; production instances resolve the
    /// HTTP client dynamically per request via [`swap_http_client`] so runtime
    /// Tor mode changes take effect immediately.
    client: Option<reqwest::Client>,
    pub base: String,
    pub api_key: Zeroizing<String>,
    /// Talking to a relay, which means no key of our own and no referral to
    /// set: both belong to the relay.
    pub relay: bool,
}

/// Why a request did not produce a JSON body.
///
/// The split exists so one caller can retry the case worth retrying: a
/// request that never reached the service. A status the service answered
/// with, or a timeout it was already given 20s to answer, would only
/// repeat itself.
enum Fetch {
    /// The connection was never made.
    Transient(String),
    /// The service answered, or the request used up its time.
    Final(String),
}

impl Fetch {
    fn message(self) -> String {
        match self {
            Fetch::Transient(m) | Fetch::Final(m) => m,
        }
    }
}

impl CypherGoat {
    /// A direct client: [`API_BASE`] plus a key of our own.
    pub fn new(api_key: String) -> Self {
        Self::build(API_BASE.to_string(), api_key.trim().to_string(), false)
    }

    /// A relay client: its base URL, and no key or referral here.
    pub fn via_relay(base: String) -> Self {
        Self::build(base.trim_end_matches('/').to_string(), String::new(), true)
    }

    /// The client the configuration asks for: a relay when one is set, else
    /// a direct client with whatever key the environment holds.
    pub fn from_env() -> Self {
        match relay_choice(std::env::var(RELAY_ENV).ok().as_deref()) {
            Some(base) => Self::via_relay(base),
            None => Self::new(api_key()),
        }
    }

    fn build(base: String, api_key: String, relay: bool) -> Self {
        Self {
            client: None,
            base,
            api_key: Zeroizing::new(api_key),
            relay,
        }
    }

    fn http_client(&self) -> Result<reqwest::Client, String> {
        if let Some(client) = &self.client {
            return Ok(client.clone());
        }
        swap_http_client()
    }

    /// Whether a quote or a swap can be attempted: a relay needs nothing
    /// from this machine, a direct client needs its key.
    pub fn ready(&self) -> bool {
        self.relay || !self.api_key.is_empty()
    }

    /// Fail before a swap request when Tor is the route and its SOCKS port
    /// is not up. reqwest reports that as a bare connection error after the
    /// request times out; the probe names the process that is missing.
    pub async fn preflight(&self) -> Result<(), String> {
        crate::tor::reachable().await
    }

    /// The catalogue of assets and chains.
    ///
    /// The built-in list is deliberately not merged in: a chain this
    /// build once knew and the service has dropped cannot be quoted, so
    /// offering it would only produce a request that fails.
    pub async fn assets(&self) -> Result<Vec<Asset>, String> {
        self.preflight().await?;
        self.assets_from(coins_url(crate::tor::mode())).await
    }

    async fn assets_from(&self, url: &str) -> Result<Vec<Asset>, String> {
        let client = self.http_client()?;
        let res = client
            .get(url)
            .send()
            .await
            .map_err(|e| unreachable(e, url))?;
        let status = res.status();
        if !status.is_success() {
            return Err(format!("coins: HTTP {}", status.as_u16()));
        }
        let body = crate::read_text_limited(res, crate::MAX_HTTP_BODY_JSON)
            .await
            .map_err(|e| format!("coins: {e}"))?;
        let list = parse_assets(&body);
        if list.is_empty() {
            return Err("coins: empty catalogue".to_string());
        }
        Ok(list)
    }

    async fn get(&self, path: &str, params: Vec<(String, String)>) -> Result<Value, Fetch> {
        let client = self
            .http_client()
            .map_err(|e| Fetch::Final(format!("cyphergoat: {e}")))?;
        let url = format!("{}{}", self.base, path);
        let mut req = client.get(&url).query(&params);
        // A relay is not given the key: it has its own, and sending ours
        // would put a credential in a third party's request log.
        if !self.relay {
            let auth = Zeroizing::new(format!("Bearer {}", self.api_key.as_str()));
            req = req.header("Authorization", auth.as_str());
        }
        let res = req.send().await.map_err(|e| {
            // Classified before `unreachable` takes the error: a
            // connection that was never made can be asked again, while
            // a timeout has already spent the client's 20s on it.
            let transient = !e.is_timeout() && (e.is_connect() || e.is_request());
            let why = unreachable(e, &url);
            if transient {
                Fetch::Transient(why)
            } else {
                Fetch::Final(why)
            }
        })?;
        let status = res.status();
        let body = crate::read_text_limited(res, crate::MAX_HTTP_BODY_JSON)
            .await
            .map_err(|e| Fetch::Final(format!("cyphergoat: {e}")))?;
        if !status.is_success() {
            // The error body is either `{"error": "why"}` or an empty
            // `{"error": {}}`. The string is the message worth showing;
            // an unnamed object says nothing the status has not already
            // said, so the raw JSON stays off the screen. A body that is
            // not that shape (an HTML error page, say) is truncated and
            // stripped of control characters before display.
            let parsed = serde_json::from_str::<Value>(&body).ok();
            let why = match parsed {
                Some(v) if v.get("error").is_some() => v
                    .get("error")
                    .and_then(Value::as_str)
                    .map(|s| crate::sanitize_error_snippet(s, 200))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("HTTP {}", status.as_u16())),
                _ => {
                    let snippet = crate::sanitize_error_snippet(&body, 200);
                    if snippet.is_empty() {
                        format!("HTTP {}", status.as_u16())
                    } else {
                        format!("HTTP {} {snippet}", status.as_u16())
                    }
                }
            };
            return Err(Fetch::Final(format!("cyphergoat: {}", why.trim())));
        }
        serde_json::from_str(&body).map_err(|e| Fetch::Final(format!("json: {e}")))
    }

    /// Best-rate quote + the full partner list, best first.
    pub async fn quote(
        &self,
        ticker_from: &str,
        ticker_to: &str,
        network_from: &str,
        network_to: &str,
        amount_from: f64,
        rate_mode: RateMode,
    ) -> Result<Rate, String> {
        let params: Vec<(String, String)> = vec![
            ("coin1".into(), ticker_from.into()),
            ("coin2".into(), ticker_to.into()),
            ("network1".into(), network_from.into()),
            ("network2".into(), network_to.into()),
            ("amount".into(), amount_from.to_string()),
            ("best".into(), "false".into()),
            (
                "fixed".into(),
                if rate_mode.is_fixed() { "true" } else { "false" }.into(),
            ),
        ];
        let v = match self.get("/estimate", params.clone()).await {
            Ok(v) => v,
            Err(Fetch::Final(why)) => return Err(why),
            // Nothing was sent, so nothing was quoted and asking again is
            // free: a dropped socket or a service that is restarting
            // usually clears on the second try. One retry only.
            Err(Fetch::Transient(_)) => {
                tokio::time::sleep(Duration::from_millis(250)).await;
                self.get("/estimate", params)
                    .await
                    .map_err(Fetch::message)?
            }
        };
        // `rates` is an object holding `Results`; the older flat array is
        // still accepted so an API that trims the wrapper keeps working.
        let results = v
            .pointer("/rates/Results")
            .and_then(Value::as_array)
            .or_else(|| v.get("rates").and_then(Value::as_array))
            .cloned()
            .unwrap_or_default();
        if results.is_empty() {
            return Err("cyphergoat: no rates for that pair".to_string());
        }
        let mut quotes: Vec<Quote> = results
            .iter()
            .map(|q| Quote {
                provider: str_field(q, "Exchange"),
                amount_to: num(&q["Amount"]),
                kyc_level: num(&q["KYCScore"]).clamp(0.0, 255.0) as u8,
            })
            .collect();
        quotes.sort_by(|a, b| {
            b.amount_to
                .partial_cmp(&a.amount_to)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let best = quotes.first().cloned().unwrap_or_default();
        let actual_mode = match v.get("fixed").and_then(Value::as_bool) {
            Some(true) => RateMode::Fixed,
            Some(false) => RateMode::Floating,
            None => rate_mode,
        };
        Ok(Rate {
            trade_id: str_field(&v["rates"], "EstimateId"),
            amount_from,
            amount_to: best.amount_to,
            provider: best.provider,
            quotes,
            min_from: num(&v["min"]),
            rail: Rail::CypherGoat,
            rate_mode: actual_mode,
        })
    }

    /// Create the swap. Returns deposit details: send funds there.
    #[allow(clippy::too_many_arguments)]
    pub async fn create(
        &self,
        estimate_id: &str,
        ticker_from: &str,
        ticker_to: &str,
        network_from: &str,
        network_to: &str,
        amount_from: f64,
        address: &str,
        provider: &str,
        rate_mode: RateMode,
    ) -> Result<Trade, String> {
        let mut extra = vec![
            ("coin1".to_string(), ticker_from.to_string()),
            ("coin2".to_string(), ticker_to.to_string()),
            ("network1".to_string(), network_from.to_string()),
            ("network2".to_string(), network_to.to_string()),
            ("amount".to_string(), amount_from.to_string()),
            ("address".to_string(), address.to_string()),
            ("partner".to_string(), provider.to_string()),
            (
                "fixed".to_string(),
                if rate_mode.is_fixed() {
                    "true"
                } else {
                    "false"
                }
                .to_string(),
            ),
        ];
        // Who gets the commission, and which client sent the swap. Through a
        // relay these are the relay's to set, and it overwrites them anyway.
        if !self.relay {
            extra.push(("affiliate".to_string(), affiliate()));
            extra.push(("source".to_string(), "xmrtui".to_string()));
        }
        if !estimate_id.is_empty() {
            extra.push(("estimateid".to_string(), estimate_id.to_string()));
        }
        // Never retried: a swap that was created despite a lost answer
        // must not be created a second time.
        let v = self
            .get("/swap", extra)
            .await
            .map_err(Fetch::message)
            .map_err(|e| {
                // Name the order in the refusal: the status alone (and
                // the `{"error": {}}` bodies behind it) says nothing
                // about which amount or partner was turned away. The
                // payout address stays out of it — a refusal is not a
                // place to repeat a secret.
                format!("{e} — {ticker_from}→{ticker_to} {amount_from} via {provider}")
            })?;
        if let Some(detail) = cyphergoat_body_error(&v) {
            return Err(format!("cyphergoat: {detail}"));
        }
        let mut trade = parse_trade(&v);
        if trade.deposit_addr.is_empty() {
            return Err("cyphergoat: swap created without a deposit address".to_string());
        }
        if rate_mode.is_fixed() {
            trade.rate_mode = RateMode::Fixed;
        }
        Ok(trade)
    }

    /// Track a swap by the id the aggregator gave it.
    pub async fn status(&self, id: &str) -> Result<Trade, String> {
        let v = self
            .get("/transaction", vec![("id".to_string(), id.to_string())])
            .await
            .map_err(Fetch::message)?;
        Ok(parse_trade(&v))
    }
}

/// A failed send arrives as reqwest's own Display: the whole URL, query
/// string and all. That puts the amount (and, on `/swap`, the payout
/// address) on screen for no reason and says nothing a user can act on, so
/// name the host and the route the request took instead. A quote that
/// worked before usually fails because Tor is the route and it is not up.
fn unreachable(e: reqwest::Error, url: &str) -> String {
    unreachable_label(e, url, "cyphergoat")
}

fn unreachable_label(e: reqwest::Error, url: &str, label: &str) -> String {
    // A request this build could not even construct is our bug, not a
    // network symptom; its own text is the useful part.
    if e.is_builder() {
        return format!("{label}: {e}");
    }
    let host = url
        .split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or(url);
    let what = if e.is_timeout() {
        "no answer from"
    } else {
        "could not reach"
    };
    match crate::tor::mode() {
        crate::tor::Mode::Off => format!("{label}: {what} {host} — check the network"),
        _ => format!(
            "{label}: {what} {host} via tor socks {} — is tor running?",
            crate::tor::socks_addr()
        ),
    }
}

/// Extract an inline error message from a 200-OK CypherGoat JSON payload.
/// Prefers `message` over `error` (never lexicographic `.max()`).
fn cyphergoat_body_error(v: &Value) -> Option<String> {
    let err_val = v.get("error")?;
    if err_val.is_null() || err_val == &Value::Bool(false) {
        return None;
    }
    let msg = crate::sanitize_error_snippet(&str_field(v, "message"), 200);
    if !msg.is_empty() {
        return Some(msg);
    }
    let err = err_val
        .as_str()
        .map(|s| crate::sanitize_error_snippet(s, 200))
        .unwrap_or_default();
    if !err.is_empty() {
        return Some(err);
    }
    Some("swap refused".to_string())
}

/// A `GhostSwap` partner client: one counterparty, quoted and created
/// directly, holding the deposit while the swap runs.
///
/// Auth is a bearer credential pair joined by a single colon
/// (`public:secret`); which partner account a swap belongs to — and so
/// whose commission it pays — is decided by the credentials alone,
/// with no per-request referral parameter to set.
#[derive(Clone)]
pub struct GhostSwap {
    /// Optional test-only client override; production instances resolve the
    /// HTTP client dynamically per request via [`swap_http_client`].
    client: Option<reqwest::Client>,
    /// The API base, with no trailing slash.
    pub base: String,
    /// The partner public key credential.
    pub public_key: String,
    /// The partner secret credential (zeroized on drop).
    pub secret: Zeroizing<String>,
}

impl GhostSwap {
    /// A client for the partner API with the given credentials.
    #[must_use]
    pub fn new(public_key: String, secret: String) -> Self {
        let secret = Zeroizing::new(secret);
        let trimmed_secret = secret.trim().to_string();
        Self::build(
            GHOST_API_BASE.to_string(),
            public_key.trim().to_string(),
            trimmed_secret,
        )
    }

    /// The client the environment asks for: whatever
    /// [`GHOST_PUBLIC_ENV`]/[`GHOST_SECRET_ENV`] hold, blank when unset.
    #[must_use]
    pub fn from_env() -> Self {
        let grab = |name: &str| std::env::var(name).unwrap_or_default();
        Self::new(grab(GHOST_PUBLIC_ENV), grab(GHOST_SECRET_ENV))
    }

    fn build(base: String, public_key: String, secret: String) -> Self {
        Self {
            client: None,
            base,
            public_key,
            secret: Zeroizing::new(secret),
        }
    }

    fn http_client(&self) -> Result<reqwest::Client, String> {
        if let Some(client) = &self.client {
            return Ok(client.clone());
        }
        swap_http_client()
    }

    /// Whether a quote or a swap can be attempted: both halves of the
    /// credential pair are required.
    #[must_use]
    pub fn ready(&self) -> bool {
        !self.public_key.is_empty() && !self.secret.is_empty()
    }

    /// Fail before a swap request when Tor is the route and its SOCKS port
    /// is not up, as in [`CypherGoat::preflight`].
    pub async fn preflight(&self) -> Result<(), String> {
        crate::tor::reachable().await
    }

    fn auth_header(&self) -> Zeroizing<String> {
        Zeroizing::new(format!(
            "Bearer {}:{}",
            self.public_key,
            self.secret.as_str()
        ))
    }

    async fn post(
        &self,
        path: &str,
        body: Value,
        idempotency_key: Option<&str>,
    ) -> Result<Value, String> {
        let client = self.http_client().map_err(|e| format!("ghostswap: {e}"))?;
        let url = format!("{}{}", self.base, path);
        let auth = self.auth_header();
        let mut req = client
            .post(&url)
            .header("Authorization", auth.as_str())
            .json(&body);
        if let Some(key) = idempotency_key {
            req = req.header("Idempotency-Key", key);
        }
        let res = req
            .send()
            .await
            .map_err(|e| unreachable_label(e, &url, "ghostswap"))?;
        ghost_body(res).await
    }

    async fn get(&self, path: &str) -> Result<Value, String> {
        let client = self.http_client().map_err(|e| format!("ghostswap: {e}"))?;
        let url = format!("{}{}", self.base, path);
        let auth = self.auth_header();
        let res = client
            .get(&url)
            .header("Authorization", auth.as_str())
            .send()
            .await
            .map_err(|e| unreachable_label(e, &url, "ghostswap"))?;
        ghost_body(res).await
    }

    /// A float quote. The amount shown is what the user receives after
    /// the network fee, never the gross figure.
    pub async fn quote(
        &self,
        ticker_from: &str,
        ticker_to: &str,
        network_from: &str,
        network_to: &str,
        amount_from: f64,
    ) -> Result<Rate, String> {
        let body = serde_json::json!({
            "from": ghost_ticker(ticker_from, network_from),
            "to": ghost_ticker(ticker_to, network_to),
            "amountFrom": amount_from.to_string(),
        });
        let v = self.post("/v1/quotes", body, None).await?;
        parse_ghost_quote(&v, amount_from)
    }

    /// Create the swap. Returns deposit details: send funds there.
    ///
    /// Never retried automatically: a swap created despite a lost answer
    /// must not be created a second time. A fresh idempotency key is
    /// minted per call, so asking again after a refusal is a new order;
    /// the service dedupes a repeat of the same attempt for 24 hours.
    pub async fn create(
        &self,
        ticker_from: &str,
        ticker_to: &str,
        network_from: &str,
        network_to: &str,
        amount_from: f64,
        address: &str,
    ) -> Result<Trade, String> {
        let from = ghost_ticker(ticker_from, network_from);
        let to = ghost_ticker(ticker_to, network_to);
        let body = serde_json::json!({
            "from": from,
            "to": to,
            "amountFrom": amount_from.to_string(),
            "address": address,
        });
        let key = idempotency_key();
        let v = self
            .post("/v1/swaps", body, Some(&key))
            .await
            .map_err(|e| format!("{e} — {from}→{to} {amount_from}"))?;
        let trade = parse_ghost_trade(&v);
        if trade.deposit_addr.is_empty() {
            return Err("ghostswap: swap created without a deposit address".to_string());
        }
        Ok(trade)
    }

    /// Track a swap by the id `GhostSwap` gave it.
    pub async fn status(&self, id: &str) -> Result<Trade, String> {
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err("ghostswap: invalid swap id".to_string());
        }
        let v = self.get(&format!("/v1/swaps/{id}")).await?;
        Ok(parse_ghost_trade(&v))
    }
}

/// Unified swap router owning all configured rail adapters.
///
/// Callers in `xmrtui-tui` and `xmrtui-mcp` cross this single seam instead of
/// branching on [`Rail`] for credentials, Tor preflight, quotes, creates,
/// status checks, and disclaimers.
#[derive(Clone)]
pub struct SwapRouter {
    cyphergoat: CypherGoat,
    ghostswap: GhostSwap,
}
