
impl SwapRouter {
    /// Build a router from explicit rail clients (useful in tests).
    #[must_use]
    pub fn new(cyphergoat: CypherGoat, ghostswap: GhostSwap) -> Self {
        Self {
            cyphergoat,
            ghostswap,
        }
    }

    /// Build a router from the current process environment.
    #[must_use]
    pub fn from_env() -> Self {
        Self::new(CypherGoat::from_env(), GhostSwap::from_env())
    }

    /// Whether `rail` has the credentials (or relay) needed to send requests.
    #[must_use]
    pub fn ready(&self, rail: Rail) -> bool {
        match rail {
            Rail::CypherGoat => self.cyphergoat.ready(),
            Rail::GhostSwap => GHOSTSWAP_ENABLED && self.ghostswap.ready(),
        }
    }

    /// The missing-credentials message for `rail`.
    #[must_use]
    pub fn missing_key_message(rail: Rail) -> &'static str {
        match rail {
            Rail::CypherGoat => NO_KEY,
            Rail::GhostSwap => NO_KEY_GHOST,
        }
    }

    /// The counterparty/commission disclaimer for `rail`.
    #[must_use]
    pub fn note(rail: Rail) -> &'static str {
        match rail {
            Rail::CypherGoat => NOTE,
            Rail::GhostSwap => GHOST_NOTE,
        }
    }

    /// Fail fast with the rail's own missing-key message if `rail` is not ready.
    pub fn require_ready(&self, rail: Rail) -> Result<(), String> {
        if rail == Rail::GhostSwap && !GHOSTSWAP_ENABLED {
            return Err(GHOST_DISABLED.to_string());
        }
        if self.ready(rail) {
            Ok(())
        } else {
            Err(Self::missing_key_message(rail).to_string())
        }
    }

    /// Fail before a swap request when Tor is the route and its SOCKS port is down.
    pub async fn preflight(&self, rail: Rail) -> Result<(), String> {
        if rail == Rail::GhostSwap && !GHOSTSWAP_ENABLED {
            return Err(GHOST_DISABLED.to_string());
        }
        match rail {
            Rail::CypherGoat => self.cyphergoat.preflight().await,
            Rail::GhostSwap => self.ghostswap.preflight().await,
        }
    }

    /// Request a quote on `rail` (running Tor preflight first).
    #[allow(clippy::too_many_arguments)]
    pub async fn quote(
        &self,
        rail: Rail,
        ticker_from: &str,
        ticker_to: &str,
        network_from: &str,
        network_to: &str,
        amount_from: f64,
        rate_mode: RateMode,
    ) -> Result<Rate, String> {
        self.preflight(rail).await?;
        match rail {
            Rail::CypherGoat => {
                self.cyphergoat
                    .quote(
                        ticker_from,
                        ticker_to,
                        network_from,
                        network_to,
                        amount_from,
                        rate_mode,
                    )
                    .await
            }
            Rail::GhostSwap => {
                if rate_mode.is_fixed() {
                    return Err(
                        "ghostswap: fixed rate is not yet supported — switch to Floating or CypherGoat"
                            .to_string(),
                    );
                }
                self.ghostswap
                    .quote(
                        ticker_from,
                        ticker_to,
                        network_from,
                        network_to,
                        amount_from,
                    )
                    .await
            }
        }
    }

    /// Create a swap on `rail` (running Tor preflight first).
    #[allow(clippy::too_many_arguments)]
    pub async fn create(
        &self,
        rail: Rail,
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
        self.preflight(rail).await?;
        match rail {
            Rail::CypherGoat => {
                self.cyphergoat
                    .create(
                        estimate_id,
                        ticker_from,
                        ticker_to,
                        network_from,
                        network_to,
                        amount_from,
                        address,
                        provider,
                        rate_mode,
                    )
                    .await
            }
            Rail::GhostSwap => {
                if rate_mode.is_fixed() {
                    return Err(
                        "ghostswap: fixed rate is not yet supported — switch to Floating or CypherGoat"
                            .to_string(),
                    );
                }
                self.ghostswap
                    .create(
                        ticker_from,
                        ticker_to,
                        network_from,
                        network_to,
                        amount_from,
                        address,
                    )
                    .await
            }
        }
    }

    /// Fetch live status for `id` on `rail` (running Tor preflight first).
    pub async fn status(&self, rail: Rail, id: &str) -> Result<Trade, String> {
        self.preflight(rail).await?;
        match rail {
            Rail::CypherGoat => self.cyphergoat.status(id).await,
            Rail::GhostSwap => self.ghostswap.status(id).await,
        }
    }
}

static SWAP_CLIENTS: OnceLock<Mutex<HashMap<Option<String>, reqwest::Client>>> = OnceLock::new();

/// Resolve the HTTP client for swap providers dynamically from the current
/// Tor proxy setting, caching one client per proxy key and failing closed on
/// proxy or client build errors.
fn swap_http_client() -> Result<reqwest::Client, String> {
    swap_http_client_for(crate::tor::proxy_url())
}

fn swap_http_client_for(proxy: Option<String>) -> Result<reqwest::Client, String> {
    let mut clients = SWAP_CLIENTS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(client) = clients.get(&proxy) {
        return Ok(client.clone());
    }
    let mut builder = crate::tor::client_builder().timeout(Duration::from_secs(20));
    if let Some(ref p) = proxy {
        let px = reqwest::Proxy::all(p).map_err(|e| format!("tor proxy: {e}"))?;
        let no_proxy = reqwest::NoProxy::from_string("127.0.0.1,::1,localhost")
            .ok_or_else(|| "tor proxy: bad no-proxy list".to_string())?;
        builder = builder.proxy(px.no_proxy(Some(no_proxy)));
    }
    let client = builder.build().map_err(|e| format!("swap client: {e}"))?;
    clients.insert(proxy, client.clone());
    Ok(client)
}

/// Read a GhostSwap response: the error envelope names its reason, and
/// anything else is the HTTP status. The URL and headers never ride
/// along — they carry the credential pair and the payout address.
async fn ghost_body(res: reqwest::Response) -> Result<Value, String> {
    let status = res.status();
    let body = crate::read_text_limited(res, crate::MAX_HTTP_BODY_JSON)
        .await
        .map_err(|e| format!("ghostswap: {e}"))?;
    if !status.is_success() {
        return Err(ghost_error(&body, status.as_u16()));
    }
    serde_json::from_str(&body).map_err(|e| format!("ghostswap: json: {e}"))
}

/// The envelope is `{"error": {"type", "code", "message", "param"}}`;
/// the message is the part worth showing, with its code beside it.
fn ghost_error(body: &str, status: u16) -> String {
    let parsed = serde_json::from_str::<Value>(body).ok();
    let err = parsed.as_ref().and_then(|v| v.get("error"));
    let message = err.map_or_else(String::new, |e| {
        crate::sanitize_error_snippet(&str_field(e, "message"), 200)
    });
    if message.is_empty() {
        return format!("ghostswap: HTTP {status}");
    }
    let code = err.map_or_else(String::new, |e| {
        crate::sanitize_error_snippet(&str_field(e, "code"), 64)
    });
    if code.is_empty() {
        format!("ghostswap: {message}")
    } else {
        format!("ghostswap: {message} ({code})")
    }
}

/// A quote becomes a one-row [`Rate`]: the counterparty is the only
/// provider, and its received amount is already net of the network fee.
fn parse_ghost_quote(v: &Value, amount_from: f64) -> Result<Rate, String> {
    let q = v.get("quote").filter(|x| x.is_object()).unwrap_or(v);
    let mut amount_to = num(&q["amountUserReceives"]);
    if amount_to <= 0.0 {
        amount_to = num(&q["amountTo"]);
    }
    if amount_to <= 0.0 {
        return Err("ghostswap: quote without an amount".to_string());
    }
    let quoted_from = num(&q["amountFrom"]);
    Ok(Rate {
        trade_id: String::new(),
        amount_from: if quoted_from > 0.0 {
            quoted_from
        } else {
            amount_from
        },
        amount_to,
        provider: "GhostSwap".to_string(),
        quotes: vec![Quote {
            provider: "GhostSwap".to_string(),
            amount_to,
            // No verification level is published for the counterparty
            // itself; claiming "none" would be a promise nobody made.
            kyc_level: 2,
        }],
        min_from: num(&q["min"]),
        rail: Rail::GhostSwap,
        rate_mode: RateMode::Floating,
    })
}

/// `/v1/swaps` answers `{"swap": {…}}`; a bare swap object is accepted
/// too, as with [`parse_trade`]. The received amount is the expected
/// payout minus the network fee the quote already accounted for.
fn parse_ghost_trade(v: &Value) -> Trade {
    let s = v.get("swap").filter(|x| x.is_object()).unwrap_or(v);
    let id = str_field(s, "id");
    let expected = num(&s["amountExpectedTo"]);
    let fee = num(&s["networkFee"]);
    let amount_to = if expected > 0.0 && fee > 0.0 && fee < expected {
        expected - fee
    } else {
        expected
    };
    Trade {
        trade_id: if id.is_empty() {
            str_field(s, "providerSwapId")
        } else {
            id
        },
        rail: Rail::GhostSwap,
        rate_mode: RateMode::Floating,
        status: TradeStatus::parse(&str_field(s, "status").to_lowercase()),
        deposit_addr: str_field(s, "payinAddress"),
        deposit_memo: String::new(),
        payout_addr: str_field(s, "payoutAddress"),
        amount_from: num(&s["amountFrom"]),
        amount_to,
        provider: "GhostSwap".to_string(),
        ticker_from: str_field(s, "from").to_lowercase(),
        ticker_to: str_field(s, "to").to_lowercase(),
    }
}

/// A fresh UUID v4 per create attempt, minted from the OS-seeded RNG:
/// the service dedupes a repeat of the same attempt for 24 hours, and a
/// new attempt is a new order by definition.
fn idempotency_key() -> String {
    use rand_core::{OsRng, RngCore as _};
    let mut b = [0u8; 16];
    OsRng.fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

/// TUI-side swap state (no network here; main.rs drives the client).
#[derive(Default)]
pub struct SwapState {
    pub from: String,
    pub to: String,
    /// The chain each side moves on, as picked from the catalogue. Empty
    /// means the ticker's usual chain ([`ticker_net`]), which is what a
    /// ticker typed by hand gets.
    pub from_net: String,
    pub to_net: String,
    pub amount: String,
    pub payout_addr: String,
    /// Show the payout field as the address itself instead of the name
    /// this wallet keeps for it. Display only: the address submitted is
    /// the same either way.
    pub show_payout_addr: bool,
    pub rate: Option<Rate>,
    pub trade: Option<Trade>,
    /// The rail new quotes are asked of this session. In memory only:
    /// which counterparty someone traded with is not persisted.
    pub rail: Rail,
    /// Whether new quotes request a floating (market) or fixed (locked) rate.
    pub rate_mode: RateMode,
    /// Encrypted swap history mirrored from the currently unlocked wallet.
    pub history: Vec<SavedOrder>,
    /// Whether the swap history view is currently open on the Swap pane.
    pub history_open: bool,
    /// Selected row index in the swap history view.
    pub history_sel: usize,
    pub message: String,
}

impl SwapState {
    /// The chain for one side: what was picked, else the ticker's usual
    /// one. Never empty for a non-empty ticker.
    ///
    /// A picked chain is only used while the ticker is actually offered
    /// on it: a ticker edited by hand leaves the old chain behind, and
    /// quoting that pair would ask for a market that does not exist.
    pub fn net_of(&self, from_side: bool, assets: &[Asset]) -> String {
        let (net, ticker) = if from_side {
            (&self.from_net, &self.from)
        } else {
            (&self.to_net, &self.to)
        };
        let net = net.trim().to_lowercase();
        let t = ticker.trim().to_lowercase();
        let offered = assets.is_empty() || assets.iter().any(|a| a.ticker == t && a.network == net);
        if !net.is_empty() && offered {
            return net;
        }
        ticker_net(ticker)
    }

    /// Whether the ticker is offered on more than one chain, which is
    /// what decides whether a field has to name the chain it means.
    pub fn multi_net(ticker: &str, assets: &[Asset]) -> bool {
        let t = ticker.trim().to_lowercase();
        let mut first: Option<&str> = None;
        for a in assets.iter().filter(|a| a.ticker == t) {
            match first {
                Some(n) if n != a.network => return true,
                _ => first = Some(&a.network),
            }
        }
        false
    }
}
