//! Instant swaps via the Trocador aggregator.
//!
//! One HTTP client, many providers. Fees: `markup` (0/1/1.65/3 %) is
//! Trocador's partner commission, OR omit it and Trocador shares half its
//! own commission. Either way the app earns on every swap.
//!
//! UI rule: the Swap tab discloses "this app earns a referral fee".

use serde_json::Value;

pub const FEE_NOTE: &str = "Note: this app earns a referral fee on swaps.";

/// The partner key compiled into this build, or empty when the build had
/// none. Baked at compile time on purpose: a released binary must not be
/// repointable at another account's referral earnings, and the key is
/// read by anyone who runs `strings` on it — so it ships with the build,
/// not with a config file. Build with `TROCADOR_API_KEY=... cargo build`.
pub const BUILT_IN_KEY: &str = match option_env!("TROCADOR_API_KEY") {
    Some(k) => k,
    None => "",
};

/// Network each ticker trades on. Anything not listed rides its own
/// mainnet, which is what the aggregator expects for the long tail.
/// Shared by the TUI and the MCP server so the two can never disagree
/// about which network a swap is quoted against.
pub fn ticker_net(t: &str) -> &'static str {
    match t.to_lowercase().as_str() {
        "eth" | "usdt" | "usdc" => "ERC20",
        "trx" => "TRC20",
        _ => "Mainnet",
    }
}

/// Parse a JSON number-or-string into f64.
fn num(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn str_field(v: &Value, key: &str) -> String {
    v.get(key)
        .map(|x| {
            if let Some(s) = x.as_str() {
                s.to_string()
            } else {
                x.to_string()
            }
        })
        .unwrap_or_default()
}

#[derive(Clone, Default)]
pub struct Quote {
    pub provider: String,
    pub amount_to: f64,
    pub kyc: String,
}

#[derive(Clone, Default)]
pub struct Rate {
    pub trade_id: String,
    pub amount_from: f64,
    pub amount_to: f64,
    pub provider: String,
    pub quotes: Vec<Quote>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub enum TradeStatus {
    #[default]
    Unknown,
    New,
    Waiting,
    Confirming,
    Sending,
    Finished,
    Failed,
    Expired,
    Halted,
    Refunded,
}

impl TradeStatus {
    /// Infallible by design (unknown strings map to a default), so this
    /// is deliberately not `FromStr` — hence not named `from_str`.
    pub fn parse(s: &str) -> Self {
        match s {
            "new" => Self::New,
            "waiting" => Self::Waiting,
            "confirming" => Self::Confirming,
            "sending" => Self::Sending,
            "finished" => Self::Finished,
            "failed" => Self::Failed,
            "expired" => Self::Expired,
            "halted" => Self::Halted,
            "refunded" => Self::Refunded,
            _ => Self::Unknown,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::New => "quoted (not created)",
            Self::Waiting => "waiting for deposit",
            Self::Confirming => "deposit confirming",
            Self::Sending => "provider sending",
            Self::Finished => "finished",
            Self::Failed => "failed — contact support",
            Self::Expired => "expired",
            Self::Halted => "halted — contact support",
            Self::Refunded => "refunded",
        }
    }

    pub fn done(&self) -> bool {
        matches!(
            self,
            Self::Finished | Self::Failed | Self::Expired | Self::Halted | Self::Refunded
        )
    }
}

#[derive(Clone, Default)]
pub struct Trade {
    pub trade_id: String,
    pub status: TradeStatus,
    pub deposit_addr: String,
    pub deposit_memo: String,
    pub payout_addr: String,
    pub amount_from: f64,
    pub amount_to: f64,
    pub provider: String,
    pub ticker_from: String,
    pub ticker_to: String,
}

fn parse_trade(v: &Value) -> Trade {
    Trade {
        trade_id: str_field(v, "trade_id"),
        status: TradeStatus::parse(&str_field(v, "status")),
        deposit_addr: str_field(v, "address_provider"),
        deposit_memo: str_field(v, "address_provider_memo"),
        payout_addr: str_field(v, "address_user"),
        amount_from: num(&v["amount_from"]),
        amount_to: num(&v["amount_to"]),
        provider: str_field(v, "provider"),
        ticker_from: str_field(v, "ticker_from"),
        ticker_to: str_field(v, "ticker_to"),
    }
}

#[derive(Clone)]
pub struct Trocador {
    client: reqwest::Client,
    pub base: String,
    pub api_key: String,
    /// Partner commission: "0", "1", "1.65" or "3". Empty = revenue share.
    pub markup: String,
}

impl Trocador {
    pub fn new(api_key: String, markup: String) -> Self {
        Self {
            client: reqwest::Client::new(),
            base: "https://trocador.app".to_string(),
            api_key,
            markup,
        }
    }

    fn params(&self) -> Vec<(String, String)> {
        let mut p = vec![("api_key".to_string(), self.api_key.clone())];
        if !self.markup.is_empty() {
            p.push(("markup".to_string(), self.markup.clone()));
        }
        p
    }

    async fn get(&self, path: &str, extra: Vec<(String, String)>) -> Result<Value, String> {
        let mut q = self.params();
        q.extend(extra);
        let url = format!("{}{}", self.base, path);
        let res = self
            .client
            .get(&url)
            .header("API-Key", &self.api_key)
            .query(&q)
            .send()
            .await
            .map_err(|e| format!("http: {e}"))?;
        if !res.status().is_success() {
            let body = res.text().await.unwrap_or_default();
            return Err(format!("trocador: {body}"));
        }
        res.json::<Value>().await.map_err(|e| format!("json: {e}"))
    }

    /// Best-rate quote + full provider list for comparison.
    pub async fn quote(
        &self,
        ticker_from: &str,
        ticker_to: &str,
        network_from: &str,
        network_to: &str,
        amount_from: f64,
    ) -> Result<Rate, String> {
        let v = self
            .get(
                "/api/new_rate",
                vec![
                    ("ticker_from".into(), ticker_from.into()),
                    ("ticker_to".into(), ticker_to.into()),
                    ("network_from".into(), network_from.into()),
                    ("network_to".into(), network_to.into()),
                    ("amount_from".into(), amount_from.to_string()),
                    ("best_only".into(), "True".into()),
                ],
            )
            .await?;
        let mut quotes = vec![];
        if let Some(arr) = v.get("quotes").and_then(|q| q.as_array()) {
            for q in arr {
                quotes.push(Quote {
                    provider: str_field(q, "provider"),
                    amount_to: num(&q["amount_to"]),
                    kyc: str_field(q, "kyc"),
                });
            }
        }
        Ok(Rate {
            trade_id: str_field(&v, "trade_id"),
            amount_from: num(&v["amount_from"]),
            amount_to: num(&v["amount_to"]),
            provider: str_field(&v, "provider"),
            quotes,
        })
    }

    /// Create the swap. Returns deposit details: send funds there.
    #[allow(clippy::too_many_arguments)]
    pub async fn create(
        &self,
        rate_id: &str,
        ticker_from: &str,
        ticker_to: &str,
        network_from: &str,
        network_to: &str,
        amount_from: f64,
        address: &str,
        refund: &str,
        provider: &str,
        fixed: bool,
    ) -> Result<Trade, String> {
        let mut extra = vec![
            ("ticker_from".to_string(), ticker_from.to_string()),
            ("ticker_to".to_string(), ticker_to.to_string()),
            ("network_from".to_string(), network_from.to_string()),
            ("network_to".to_string(), network_to.to_string()),
            ("amount_from".to_string(), amount_from.to_string()),
            ("address".to_string(), address.to_string()),
            ("provider".to_string(), provider.to_string()),
            (
                "fixed".to_string(),
                if fixed { "True" } else { "False" }.to_string(),
            ),
        ];
        if !rate_id.is_empty() {
            extra.push(("id".to_string(), rate_id.to_string()));
        }
        if !refund.is_empty() {
            extra.push(("refund".to_string(), refund.to_string()));
        }
        let v = self.get("/api/new_trade", extra).await?;
        if v.get("error").is_some() {
            return Err(format!(
                "trocador: {}",
                str_field(&v, "message").max(str_field(&v, "error"))
            ));
        }
        Ok(parse_trade(&v))
    }

    pub async fn status(&self, trade_id: &str) -> Result<Trade, String> {
        let v = self
            .get("/api/trade", vec![("id".to_string(), trade_id.to_string())])
            .await?;
        let first = v
            .as_array()
            .and_then(|a| a.first())
            .ok_or_else(|| "empty status response".to_string())?;
        Ok(parse_trade(first))
    }
}

/// TUI-side swap state (no network here; main.rs drives the client).
#[derive(Default)]
pub struct SwapState {
    pub trocador_key: String,
    pub markup: String,
    pub from: String,
    pub to: String,
    pub amount: String,
    pub payout_addr: String,
    pub rate: Option<Rate>,
    pub trade: Option<Trade>,
    pub message: String,
}
