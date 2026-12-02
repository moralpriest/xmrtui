//! Instant swaps via the CypherGoat aggregator.
//!
//! One key, many exchanges: `/estimate` ranks every partner's rate and
//! `/swap` is created with the one that was picked. CypherGoat takes no
//! cut of a swap and holds no funds — the exchange named in the quote is
//! the one that gets paid. A created swap carries this build's affiliate
//! code (see [`AFFILIATE`]), which is how a referral earns its share
//! without changing the rate the user is shown.
//!
//! The key is a credential, so it is read from the environment at run
//! time rather than baked into the binary. The repo's `.env` is picked
//! up at startup (see [`load_key_from_dotenv`]) so `cargo run` works
//! without exporting anything by hand.

use serde_json::Value;

/// Where swaps are quoted and created. Shared by the TUI and the MCP
/// server so the two can never disagree about the aggregator.
pub const API_BASE: &str = "https://api.cyphergoat.com";

/// The environment variable holding the API key.
pub const KEY_ENV: &str = "CYPHERGOAT_API_KEY";

/// The name this repository's `.env` has used for the same key.
pub const KEY_ENV_ALT: &str = "CypherGoat_API";

/// What the swap screen says when no key is configured.
pub const NO_KEY: &str = "no cyphergoat key — set CYPHERGOAT_API_KEY";

/// What the caller is told about who takes a cut.
pub const NOTE: &str = "Rates from CypherGoat, a non-custodial aggregator: it adds no fee of its own and holds no funds. The exchange named in the quote handles the swap.";

/// The affiliate code sent with every created swap, so completed swaps
/// pay this project's referral commission. It does not change a quote:
/// the percentage comes out of CypherGoat's own cut, not the user's.
pub const AFFILIATE: &str = "CGE4907244";

/// Overrides [`AFFILIATE`] for a fork or a second deployment.
pub const AFFILIATE_ENV: &str = "CYPHERGOAT_AFFILIATE";

/// The affiliate code for a new swap: the environment's when it is set,
/// else the built-in referral.
pub fn affiliate() -> String {
    for name in [AFFILIATE_ENV, "CYPHERGOAT_REF"] {
        if let Ok(v) = std::env::var(name) {
            let v = affiliate_choice(Some(&v));
            if !v.is_empty() {
                return v;
            }
        }
    }
    AFFILIATE.to_string()
}

/// An override is trimmed and blank counts as absent, so an empty export
/// cannot silently drop the referral.
fn affiliate_choice(env: Option<&str>) -> String {
    env.map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(AFFILIATE)
        .to_string()
}

pub fn api_key() -> String {
    for name in [KEY_ENV, KEY_ENV_ALT] {
        if let Ok(v) = std::env::var(name) {
            let v = v.trim().to_string();
            if !v.is_empty() {
                return v;
            }
        }
    }
    String::new()
}

/// Read the key out of `./.env`.
///
/// Only the one variable is read: a `.env` is a file in whatever
/// directory the binary was launched from, and handing it the power to
/// redefine the whole environment would be a way to redirect a swap.
/// A missing file or a missing line leaves the environment alone.
///
/// The file wins over a variable that is already set, unlike the usual
/// dotenv rule: this file is the credential a checkout is configured
/// with, and a placeholder left in the environment should not shadow it.
pub fn load_key_from_dotenv() {
    let Ok(text) = std::fs::read_to_string(".env") else {
        return;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k.trim() != KEY_ENV && k.trim() != KEY_ENV_ALT {
            continue;
        }
        let v = v.split(" #").next().unwrap_or(v).trim();
        let v = v.trim_matches(|c| c == '"' || c == '\'');
        if !v.is_empty() {
            std::env::set_var(KEY_ENV, v);
            return;
        }
    }
}

/// Network name CypherGoat expects: the lowercase chain id. Coins with a
/// single network use their own ticker; the two with several have to
/// pick one, and these are the ones people mean — Tether on Tron, USDC
/// on Ethereum.
pub fn ticker_net(t: &str) -> String {
    match t.to_lowercase().as_str() {
        "usdt" => "tron".to_string(),
        "usdc" => "eth".to_string(),
        other => other.to_string(),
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
    /// CypherGoat's verification level for this partner: 0 says it does
    /// not routinely ask for identity, 1 that it asks infrequently, 2
    /// that it may ask. It is a risk rating, not a promise — every
    /// partner can still ask where its policy or the law requires.
    pub kyc_level: u8,
}

impl Quote {
    /// Short label for the level, for a table cell.
    pub fn kyc_label(&self) -> &'static str {
        match self.kyc_level {
            0 => "none",
            1 => "rare",
            _ => "may ask",
        }
    }

    /// What the level actually claims, worded like CypherGoat's own UI
    /// so a caller cannot read `none` as a guarantee.
    pub fn kyc_note(&self) -> &'static str {
        match self.kyc_level {
            0 => "says it does not routinely ask for ID, though it may where its policy or the law requires",
            1 => "says it asks for ID infrequently",
            _ => "may ask for ID",
        }
    }
}

#[derive(Clone, Default)]
pub struct Rate {
    /// CypherGoat's estimate id, passed back when the swap is created so
    /// the deposit amount is the one that was quoted.
    pub trade_id: String,
    pub amount_from: f64,
    pub amount_to: f64,
    pub provider: String,
    pub quotes: Vec<Quote>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
            "waiting" | "pending" => Self::Waiting,
            "confirming" => Self::Confirming,
            "sending" | "exchanging" | "exchange" => Self::Sending,
            "finished" | "complete" | "completed" | "done" => Self::Finished,
            "failed" | "cancelled" | "canceled" => Self::Failed,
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
    /// CypherGoat's id for the transaction (`CG-…`), which is what
    /// `/transaction` is looked up by.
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
    }
}

#[derive(Clone)]
pub struct CypherGoat {
    client: reqwest::Client,
    pub base: String,
    pub api_key: String,
}

impl CypherGoat {
    pub fn new(api_key: String) -> Self {
        Self {
            client: crate::tor::proxy_builder(reqwest::Client::builder())
                .build()
                .unwrap_or_default(),
            base: API_BASE.to_string(),
            api_key: api_key.trim().to_string(),
        }
    }

    async fn get(&self, path: &str, params: Vec<(String, String)>) -> Result<Value, String> {
        let url = format!("{}{}", self.base, path);
        let res = self
            .client
            .get(&url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .query(&params)
            .send()
            .await
            .map_err(|e| format!("http: {e}"))?;
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        if !status.is_success() {
            // The error body is either `{"error": "why"}` or an empty
            // `{"error": {}}`; the bare body is the fallback worth
            // showing, not the word "cyphergoat".
            let why = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| format!("HTTP {} {body}", status.as_u16()));
            return Err(format!("cyphergoat: {}", why.trim()));
        }
        serde_json::from_str(&body).map_err(|e| format!("json: {e}"))
    }

    /// Best-rate quote + the full partner list, best first.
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
                "/estimate",
                vec![
                    ("coin1".into(), ticker_from.into()),
                    ("coin2".into(), ticker_to.into()),
                    ("network1".into(), network_from.into()),
                    ("network2".into(), network_to.into()),
                    ("amount".into(), amount_from.to_string()),
                    ("best".into(), "false".into()),
                ],
            )
            .await?;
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
        Ok(Rate {
            trade_id: str_field(&v["rates"], "EstimateId"),
            amount_from,
            amount_to: best.amount_to,
            provider: best.provider,
            quotes,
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
    ) -> Result<Trade, String> {
        let mut extra = vec![
            ("coin1".to_string(), ticker_from.to_string()),
            ("coin2".to_string(), ticker_to.to_string()),
            ("network1".to_string(), network_from.to_string()),
            ("network2".to_string(), network_to.to_string()),
            ("amount".to_string(), amount_from.to_string()),
            ("address".to_string(), address.to_string()),
            ("partner".to_string(), provider.to_string()),
            // Who gets the commission, and which client sent the swap.
            ("affiliate".to_string(), affiliate()),
            ("source".to_string(), "xmrtui".to_string()),
        ];
        if !estimate_id.is_empty() {
            extra.push(("estimateid".to_string(), estimate_id.to_string()));
        }
        let v = self.get("/swap", extra).await?;
        if v.get("error").is_some() {
            return Err(format!(
                "cyphergoat: {}",
                str_field(&v, "message").max(str_field(&v, "error"))
            ));
        }
        let trade = parse_trade(&v);
        if trade.deposit_addr.is_empty() {
            return Err("cyphergoat: swap created without a deposit address".to_string());
        }
        Ok(trade)
    }

    /// Track a swap by the id the aggregator gave it.
    pub async fn status(&self, id: &str) -> Result<Trade, String> {
        let v = self
            .get("/transaction", vec![("id".to_string(), id.to_string())])
            .await?;
        Ok(parse_trade(&v))
    }
}

/// TUI-side swap state (no network here; main.rs drives the client).
#[derive(Default)]
pub struct SwapState {
    pub from: String,
    pub to: String,
    pub amount: String,
    pub payout_addr: String,
    /// Show the payout field as the address itself instead of the name
    /// this wallet keeps for it. Display only: the address submitted is
    /// the same either way.
    pub show_payout_addr: bool,
    pub rate: Option<Rate>,
    pub trade: Option<Trade>,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape `/estimate` really returns, trimmed to three partners.
    const ESTIMATE: &str = r#"{
        "min": 0.01886,
        "rates": {
            "Results": [
                {"Exchange": "Bitania", "Amount": 0.00353161, "KYCScore": 0, "Markup": 0},
                {"Exchange": "StereoSwap", "Amount": 0.00348772, "KYCScore": 1, "Markup": 0},
                {"Exchange": "Exolix", "Amount": 0.00335466, "KYCScore": 0, "Markup": 0},
                {"Exchange": "ChangeNow", "Amount": 0.00330000, "KYCScore": 2, "Markup": 0}
            ],
            "Min": 0,
            "TradeValue_fiat": 209.48,
            "EstimateId": 4699487
        }
    }"#;

    /// A created swap: `/swap` wraps the transaction, and the deposit
    /// address is the only field the user must act on.
    const SWAP: &str = r#"{"transaction": {
        "Coin1": "xmr", "Coin2": "btc", "Network1": "xmr", "Network2": "btc",
        "Address": "bc1qexample", "EstimateAmount": 0.00353161,
        "Provider": "Bitania", "Id": "abc123", "SendAmount": 0.5,
        "Status": "waiting", "KYC": "no", "CGID": "CG-ABC123", "Done": false
    }}"#;

    #[test]
    fn an_estimate_becomes_a_ranked_run_of_quotes() {
        let v: Value = serde_json::from_str(ESTIMATE).expect("json");
        let mut quotes: Vec<Quote> = v
            .pointer("/rates/Results")
            .and_then(Value::as_array)
            .expect("results")
            .iter()
            .map(|q| Quote {
                provider: str_field(q, "Exchange"),
                amount_to: num(&q["Amount"]),
                kyc_level: num(&q["KYCScore"]).clamp(0.0, 255.0) as u8,
            })
            .collect();
        quotes.sort_by(|a, b| b.amount_to.partial_cmp(&a.amount_to).expect("order"));
        assert_eq!(quotes[0].provider, "Bitania", "best rate first");
        assert_eq!(quotes[0].kyc_level, 0);
        assert_eq!(quotes[0].kyc_label(), "none");
        assert_eq!(quotes[1].kyc_level, 1);
        assert_eq!(quotes[1].kyc_label(), "rare", "not the same as KYC");
        assert_eq!(quotes[3].kyc_label(), "may ask");
        assert!(quotes[0].kyc_note().contains("does not routinely ask"));
        assert_eq!(str_field(&v["rates"], "EstimateId"), "4699487");
    }

    #[test]
    fn a_created_swap_parses_to_a_deposit_instruction() {
        let v: Value = serde_json::from_str(SWAP).expect("json");
        let t = parse_trade(&v);
        assert_eq!(t.trade_id, "CG-ABC123", "tracked by the CGID");
        assert_eq!(t.deposit_addr, "bc1qexample");
        assert_eq!(t.status, TradeStatus::Waiting);
        assert_eq!(t.provider, "Bitania");
        assert_eq!(t.amount_from, 0.5);
        assert_eq!(t.amount_to, 0.00353161);
        assert_eq!(
            (t.ticker_from.as_str(), t.ticker_to.as_str()),
            ("xmr", "btc")
        );
        assert!(!t.status.done());
    }

    #[test]
    fn a_bare_transaction_parses_too() {
        let v: Value = serde_json::from_str(SWAP).expect("json");
        let t = parse_trade(&v["transaction"]);
        assert_eq!(t.trade_id, "CG-ABC123");
        assert_eq!(t.status, TradeStatus::Waiting);
    }

    #[test]
    fn a_done_swap_with_an_unknown_status_is_finished() {
        let mut v: Value = serde_json::from_str(SWAP).expect("json");
        v["transaction"]["Status"] = Value::String("something-new".into());
        v["transaction"]["Done"] = Value::Bool(true);
        assert_eq!(parse_trade(&v).status, TradeStatus::Finished);
    }

    #[test]
    fn the_affiliate_override_falls_back_to_the_referral() {
        assert_eq!(affiliate_choice(None), AFFILIATE);
        assert_eq!(affiliate_choice(Some(" CGE123 ")), "CGE123");
        assert_eq!(affiliate_choice(Some("   ")), AFFILIATE, "blank is absent");
    }

    #[test]
    fn networks_are_the_chain_ids_cyphergoat_uses() {
        assert_eq!(ticker_net("XMR"), "xmr");
        assert_eq!(ticker_net("usdt"), "tron", "the Tether people mean");
        assert_eq!(ticker_net("usdc"), "eth");
        assert_eq!(ticker_net("btc"), "btc");
    }
}
