//! The XMR/fiat quote the title bar shows.
//!
//! This is a display figure, not money: it is never used to size a send,
//! and a stale or missing rate changes nothing except the label. That is
//! why the poll is silent on failure — a wallet that cannot reach a price
//! API is a wallet that works.

use std::{
    collections::HashMap,
    fmt::Write as _,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::wallet::PICO;

/// How old a quote may be before the label says so. A rate that silently
/// freezes is a rate that gets treated as live.
pub const STALE_AFTER: u64 = 15 * 60;

/// Seconds between polls. CoinGecko's free tier is rate-limited, and a
/// price that moves once a minute is more than a terminal needs.
pub const POLL_SECS: u64 = 5 * 60;

/// How long an in-process quote is reused before another network request.
/// Matches the poll interval so the title fetch and a fiat send/swap lookup
/// for the same pair share one API call instead of spending another.
const CACHE_TTL: Duration = Duration::from_secs(POLL_SECS);

/// Cooldown after a failed CoinGecko call, especially HTTP 429. A rate
/// limit is per API key/IP, not per currency, so one failure pauses every
/// CoinGecko lookup until the window passes; Kraken fallback still answers
/// USD/EUR without touching CoinGecko again.
const GECKO_COOLDOWN: Duration = Duration::from_secs(60);
const GECKO_MAX_COOLDOWN: Duration = Duration::from_secs(15 * 60);

/// Price requests run in the background and no longer build a client per
/// call, so a slow Tor circuit can finish instead of failing at 10s and
/// waiting for the next poll.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Public CoinGecko history is limited to the past 365 days. Leave a
/// little room for clock skew between this process and the API.
pub const HISTORY_MAX_AGE_DAYS: u64 = 364;

/// Cap for the on-disk quote cache; the currency table is smaller.
const MAX_CACHED_QUOTES: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct Price {
    /// The currency the rate is quoted in, lowercase (`usd`, `eur`).
    pub currency: String,
    /// Fiat units per 1 XMR.
    pub per_xmr: f64,
    /// Unix seconds the quote was received.
    pub at: u64,
}

impl Price {
    /// `1 XMR ≈ $123.40`, and `(22m)` appended once the quote is older
    /// than [`STALE_AFTER`] — an honest age beats a false sense of live.
    pub fn label(&self, now: u64) -> String {
        let mut s = format!("1 XMR ≈ {}{:.2}", symbol(&self.currency), self.per_xmr);
        let age = now.saturating_sub(self.at);
        if age >= STALE_AFTER {
            let _ = write!(s, " ({})", age_text(age));
        }
        s
    }

    /// What a whole balance is worth at this rate: `≈ $1,234.56`, with
    /// the same age marker as [`Price::label`] once the quote is stale —
    /// a balance priced with an hour-old rate is a guess, and the number
    /// alone does not say so.
    pub fn amount_label(&self, pico: u64, now: u64) -> String {
        let xmr = pico as f64 / PICO as f64;
        let mut s = format!("≈ {}{}", symbol(&self.currency), money(self.per_xmr * xmr));
        let age = now.saturating_sub(self.at);
        if age >= STALE_AFTER {
            let _ = write!(s, " ({})", age_text(age));
        }
        s
    }

    /// What one transaction is worth at this rate, bare: `CA$144.32`.
    /// The activity list prints one of these per row, so the `≈` and the
    /// quote's age stay in the card head and the title bar instead of
    /// trailing every line.
    pub fn value(&self, pico: u64) -> String {
        let xmr = pico as f64 / PICO as f64;
        format!("{}{}", symbol(&self.currency), money(self.per_xmr * xmr))
    }

    /// What a whole number of XMR is worth, bare: `$144.32`. Swap
    /// amounts arrive as `f64` coin units rather than piconero, so they
    /// cannot go through [`Price::value`].
    pub fn xmr_value(&self, xmr: f64) -> String {
        format!("{}{}", symbol(&self.currency), money(self.per_xmr * xmr))
    }

    /// Parse a typed amount that may be fiat rather than XMR.
    ///
    /// Plain numbers are XMR, exactly as [`crate::wallet::parse_xmr`]
    /// reads them. A fiat amount is marked by this quote's own symbol
    /// or its currency code, in either position — `$50`, `€ 50`,
    /// `CA$50`, `50 USD`, `50usd` — and converts at this rate. A bare
    /// `$` with no rate behind it, a foreign symbol, or anything that
    /// is neither, is refused rather than guessed: silently treating
    /// `$50` as 50 XMR would be a very expensive typo.
    ///
    /// Returns the amount in piconero.
    ///
    /// # Errors
    /// The text is neither a valid XMR amount nor a fiat amount in
    /// this quote's currency, or it converts to zero.
    pub fn parse_amount(&self, text: &str) -> Result<u64, String> {
        let text = text.trim();
        // A fiat marker is this currency's symbol, or its code. The
        // code is matched case-insensitively and may hug the number.
        let sym = parse_symbol(&self.currency);
        let body = if let Some(rest) = strip_prefix_ci(text, sym) {
            rest.trim()
        } else if let Some(rest) = strip_suffix_ci(text, &self.currency) {
            rest.trim()
        } else if let Some(rest) = strip_prefix_ci(text, &self.currency) {
            rest.trim()
        } else if self.currency.eq_ignore_ascii_case("usd") {
            if let Some(rest) = strip_suffix_ci(text, "us") {
                rest.trim()
            } else if let Some(rest) = strip_prefix_ci(text, "us") {
                rest.trim()
            } else {
                return crate::wallet::parse_xmr(text);
            }
        } else {
            // No marker in this currency: plain XMR, if it parses.
            return crate::wallet::parse_xmr(text);
        };
        // A marker that belongs to a *different* currency than the
        // quote (`$50` while quoting EUR) lands here: `body` still
        // carries the foreign sign, and the number parse refuses it.
        let fiat: f64 = body
            .trim_matches(',')
            .replace(',', "")
            .parse()
            .map_err(|_| format!("not an amount in {}", self.currency.to_uppercase()))?;
        if !fiat.is_finite() || fiat <= 0.0 {
            return Err("amount must be positive".to_string());
        }
        if !self.per_xmr.is_finite() || self.per_xmr <= 0.0 {
            return Err("invalid quote rate".to_string());
        }
        let pico = (fiat / self.per_xmr * PICO as f64).round();
        if !(1.0..=(u64::MAX as f64)).contains(&pico) {
            return Err("amount converts to nothing (or overflows)".to_string());
        }
        Ok(pico as u64)
    }

    /// Parse a typed amount in `self.currency` (e.g. `$10`, `10 USD`) and
    /// convert it to coin units using `self.per_xmr` (fiat per 1 coin).
    /// Plain numbers without a fiat marker parse directly as coin units.
    pub fn parse_coin_amount(&self, text: &str) -> Result<f64, String> {
        let text = text.trim();
        let sym = parse_symbol(&self.currency);
        let body = if let Some(rest) = strip_prefix_ci(text, sym) {
            rest.trim()
        } else if let Some(rest) = strip_suffix_ci(text, &self.currency) {
            rest.trim()
        } else if let Some(rest) = strip_prefix_ci(text, &self.currency) {
            rest.trim()
        } else if self.currency.eq_ignore_ascii_case("usd") {
            if let Some(rest) = strip_suffix_ci(text, "us") {
                rest.trim()
            } else if let Some(rest) = strip_prefix_ci(text, "us") {
                rest.trim()
            } else {
                return text.parse::<f64>().map_err(|_| "not a number".to_string());
            }
        } else {
            return text.parse::<f64>().map_err(|_| "not a number".to_string());
        };
        let fiat: f64 = body
            .trim_matches(',')
            .replace(',', "")
            .parse()
            .map_err(|_| format!("not an amount in {}", self.currency.to_uppercase()))?;
        if !fiat.is_finite() || fiat <= 0.0 {
            return Err("amount must be positive".to_string());
        }
        if !self.per_xmr.is_finite() || self.per_xmr <= 0.0 {
            return Err("invalid quote rate".to_string());
        }
        let units = fiat / self.per_xmr;
        if !units.is_finite() || units <= 0.0 {
            return Err("amount converts to nothing".to_string());
        }
        Ok(units)
    }

    /// Whether `text` is written as fiat rather than XMR — it carries
    /// a currency symbol or code at either end. Used to tell the user
    /// *why* an amount needs a quote when none is loaded, instead of
    /// leaving `50 USD` as an unexplained `not a number`.
    pub fn looks_fiat(text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        // A leading sign of money: `$`, `€`, `£`, `¥`, `₹`, `₩`, `₱`,
        // `฿`, `₫`, `₦`, `₽`, `₺`, or a letter-led code prefix.
        let first = text.chars().next().unwrap();
        if !first.is_ascii_digit() && first != '.' {
            return true;
        }
        // Trailing code: `50 usd`, `50usd`, `50 CHF`.
        let tail: String = text
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_alphabetic())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        !tail.is_empty() && currency(&tail).is_some()
    }
}

/// Strip a prefix, case-insensitively for letters (`usd50`), exactly
/// otherwise (`$50` has no case to fold). Symbols are not ASCII, so
/// the fold is byte-wise on the lowered prefix length.
fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_empty() || text.len() < prefix.len() {
        return None;
    }
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix) || head == prefix)
        .then(|| &text[prefix.len()..])
}

fn strip_suffix_ci<'a>(text: &'a str, suffix: &str) -> Option<&'a str> {
    if suffix.is_empty() || text.len() < suffix.len() {
        return None;
    }
    text.get(text.len() - suffix.len()..)
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix) || tail == suffix)
        .then(|| &text[..text.len() - suffix.len()])
}

/// Two decimals, grouped by thousands. `{:.2}` alone turns a five-figure
/// balance into an unreadable run of digits, and a balance is read at a
/// glance or not at all.
fn money(v: f64) -> String {
    let s = format!("{:.2}", v);
    let (neg, unsigned) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s.as_str()),
    };
    let (int, frac) = unsigned.split_once('.').unwrap_or((unsigned, "00"));
    let mut out = String::with_capacity(s.len() + int.len() / 3);
    if neg {
        out.push('-');
    }
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out.push('.');
    out.push_str(frac);
    out
}

/// `(code, prefix printed before the number, name)`.
///
/// Restricted to currencies the app can actually quote: a code with no
/// feed would fail the poll forever, and a silent frozen label is worse
/// than refusing the word. CoinGecko quotes every row except PYG, which
/// is crossed through USD via open.er-api.com. A prefix that is a code
/// rather than a sign carries its own trailing space, so `CHF 1,234.56`
/// does not read as a symbol glued to the digits.
const CURRENCIES: &[(&str, &str, &str)] = &[
    ("usd", "$", "US dollar"),
    ("eur", "€", "euro"),
    ("gbp", "£", "pound sterling"),
    ("jpy", "¥", "Japanese yen"),
    ("cny", "CN¥", "Chinese yuan"),
    ("chf", "CHF ", "Swiss franc"),
    ("cad", "CA$", "Canadian dollar"),
    ("aud", "A$", "Australian dollar"),
    ("nzd", "NZ$", "New Zealand dollar"),
    ("hkd", "HK$", "Hong Kong dollar"),
    ("sgd", "S$", "Singapore dollar"),
    ("twd", "NT$", "Taiwan dollar"),
    ("krw", "₩", "South Korean won"),
    ("inr", "₹", "Indian rupee"),
    ("pkr", "₨", "Pakistani rupee"),
    ("bdt", "৳", "Bangladeshi taka"),
    ("lkr", "රු ", "Sri Lankan rupee"),
    ("idr", "Rp", "Indonesian rupiah"),
    ("myr", "RM", "Malaysian ringgit"),
    ("php", "₱", "Philippine peso"),
    ("thb", "฿", "Thai baht"),
    ("vnd", "₫", "Vietnamese dong"),
    ("ils", "₪", "Israeli shekel"),
    ("aed", "د.إ ", "UAE dirham"),
    ("sar", "﷼ ", "Saudi riyal"),
    ("kwd", "د.ك ", "Kuwaiti dinar"),
    ("egp", "E£", "Egyptian pound"),
    ("zar", "R", "South African rand"),
    ("ngn", "₦", "Nigerian naira"),
    ("kes", "KSh ", "Kenyan shilling"),
    ("ghs", "₵", "Ghanaian cedi"),
    ("brl", "R$", "Brazilian real"),
    ("mxn", "MX$", "Mexican peso"),
    ("ars", "AR$", "Argentine peso"),
    ("pyg", "₲", "Paraguayan guarani"),
    ("clp", "CL$", "Chilean peso"),
    ("cop", "COL$", "Colombian peso"),
    ("pen", "S/ ", "Peruvian sol"),
    ("uyu", "$U", "Uruguayan peso"),
    ("sek", "kr ", "Swedish krona"),
    ("nok", "kr ", "Norwegian krone"),
    ("dkk", "kr ", "Danish krone"),
    ("isk", "kr ", "Icelandic króna"),
    ("pln", "zł ", "Polish złoty"),
    ("czk", "Kč ", "Czech koruna"),
    ("huf", "Ft ", "Hungarian forint"),
    ("ron", "lei ", "Romanian leu"),
    ("bgn", "лв ", "Bulgarian lev"),
    ("try", "₺", "Turkish lira"),
    ("rub", "₽", "Russian ruble"),
    ("uah", "₴", "Ukrainian hryvnia"),
];

fn row(currency: &str) -> Option<&'static (&'static str, &'static str, &'static str)> {
    CURRENCIES.iter().find(|(code, _, _)| *code == currency)
}

/// Every currency on offer, in the order the picker lists them.
///
/// The list is the table itself rather than a copy: a currency the app
/// can quote and a currency in the picker must not be two different
/// sets, or the one someone picks is the one that fails the poll.
pub fn all() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    CURRENCIES.iter().copied()
}

/// What the label prints before the number. Empty for a currency the app
/// does not quote, which `currency()` has already refused by then.
pub fn symbol(currency: &str) -> &'static str {
    row(currency).map_or("", |r| r.1)
}

/// The symbol a typed amount may carry as a fiat marker. A bare ASCII
/// letter (`R` for the rand) is display only: it would read `Rs50`, the
/// rupee, or `r50` as that currency, so those need the code.
fn parse_symbol(currency: &str) -> &'static str {
    let s = symbol(currency).trim();
    if s.len() == 1 && s.as_bytes()[0].is_ascii_alphabetic() {
        ""
    } else {
        s
    }
}

/// What people call it, for a toast: `Canadian dollar`, not `cad`.
pub fn name(currency: &str) -> &'static str {
    row(currency).map_or("", |r| r.2)
}

/// Canonical lowercase code, from a code or the currency's own name —
/// `/fiat cad` and `/fiat canadian dollar` both pick CAD. `None` for one
/// we do not quote.
pub fn currency(wanted: &str) -> Option<&'static str> {
    let wanted = wanted.trim();
    if wanted.eq_ignore_ascii_case("us") {
        return Some("usd");
    }
    CURRENCIES
        .iter()
        .find(|(code, _, name)| {
            code.eq_ignore_ascii_case(wanted) || name.eq_ignore_ascii_case(wanted)
        })
        .map(|(code, _, _)| *code)
}

/// Detect a supported fiat currency code from a typed amount like `20 cad`,
/// `10 us`, `€50`, `CA$20`, `50 EUR`, or `$10`. Longer prefixes (e.g. `CA$`) are
/// checked before single-character symbols (e.g. `$`) so `CA$20` resolves to `cad`.
pub fn detect_currency(text: &str) -> Option<&'static str> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    // Check explicit currency codes at either end first (`20 cad`, `CAD 20`).
    for &(code, _, _) in CURRENCIES {
        if strip_suffix_ci(text, code).is_some() || strip_prefix_ci(text, code).is_some() {
            return Some(code);
        }
    }
    // Common shorthand: `10 us`, `10us`, `us 10` -> `usd`.
    if strip_suffix_ci(text, "us").is_some() || strip_prefix_ci(text, "us").is_some() {
        return Some("usd");
    }
    // A symbol shared by several currencies (`kr` for the Nordic kroner)
    // cannot name one of them; only the code can. Check multi-char symbols
    // (`CA$`, `A$`, `CN¥`) before single-char symbols (`$`, `¥`).
    let unique = |s: &str| {
        CURRENCIES
            .iter()
            .filter(|(_, sym, _)| sym.trim() == s)
            .count()
            == 1
    };
    for &(code, _, _) in CURRENCIES {
        let s = parse_symbol(code);
        if s.chars().count() > 1 && unique(s) && strip_prefix_ci(text, s).is_some() {
            return Some(code);
        }
    }
    for &(code, _, _) in CURRENCIES {
        let s = parse_symbol(code);
        if s.chars().count() == 1 && unique(s) && strip_prefix_ci(text, s).is_some() {
            return Some(code);
        }
    }
    None
}

/// Whether a swap ticker is a 1:1 USD stablecoin.
pub fn is_usd_stablecoin(ticker: &str) -> bool {
    matches!(
        ticker.trim().to_ascii_lowercase().as_str(),
        "usdt" | "usdc" | "dai" | "busd" | "tusd" | "usdp" | "fdusd" | "pyusd"
    )
}

/// CoinGecko asset id for common swap tickers.
pub fn coingecko_id(ticker: &str) -> Option<&'static str> {
    match ticker.trim().to_ascii_lowercase().as_str() {
        "xmr" => Some("monero"),
        "btc" => Some("bitcoin"),
        "eth" => Some("ethereum"),
        "ltc" => Some("litecoin"),
        "sol" => Some("solana"),
        "usdt" => Some("tether"),
        "usdc" => Some("usd-coin"),
        "dai" => Some("dai"),
        "bch" => Some("bitcoin-cash"),
        "doge" => Some("dogecoin"),
        "trx" => Some("tron"),
        "bnb" => Some("binancecoin"),
        "matic" | "pol" => Some("matic-network"),
        "avax" => Some("avalanche-2"),
        "ada" => Some("cardano"),
        "dot" => Some("polkadot"),
        "xrp" => Some("ripple"),
        "zec" => Some("zcash"),
        "dash" => Some("dash"),
        "ton" => Some("the-open-network"),
        "sui" => Some("sui"),
        "arb" => Some("arbitrum"),
        "op" => Some("optimism"),
        "link" => Some("chainlink"),
        _ => None,
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Clone)]
struct CachedRate {
    price: Price,
    fetched: Instant,
}

#[derive(Default)]
struct RateCache {
    entries: HashMap<(String, String), CachedRate>,
}

impl RateCache {
    fn get(&self, ticker: &str, currency: &str, now: Instant) -> Option<Price> {
        let entry = self
            .entries
            .get(&(ticker.to_string(), currency.to_string()))?;
        (now.saturating_duration_since(entry.fetched) < CACHE_TTL).then(|| entry.price.clone())
    }

    fn put(&mut self, ticker: &str, currency: &str, price: Price, now: Instant) {
        self.entries.insert(
            (ticker.to_string(), currency.to_string()),
            CachedRate {
                price,
                fetched: now,
            },
        );
    }
}

/// How long the in-process USD FX table (`open.er-api.com/v6/latest/USD`)
/// is reused before refreshing. Matches the API's `max-age=3600` header.
const FX_CACHE_TTL: Duration = Duration::from_secs(60 * 60);

struct FxTable {
    rates: HashMap<String, f64>,
    fetched: Instant,
}

static RATE_CACHE: OnceLock<Mutex<RateCache>> = OnceLock::new();
static FX_CACHE: OnceLock<Mutex<Option<FxTable>>> = OnceLock::new();
static USD_HIST_CACHE: OnceLock<Mutex<Option<HistSeries>>> = OnceLock::new();
static CLIENTS: OnceLock<Mutex<HashMap<Option<String>, reqwest::Client>>> = OnceLock::new();
static GECKO_COOLDOWN_UNTIL: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

/// One HTTP client per proxy configuration, reused across requests so
/// repeated polls share DNS answers, TLS sessions and connections instead
/// of paying a cold handshake every time.
fn http_client() -> Result<reqwest::Client, String> {
    let proxy = crate::tor::proxy_url();
    let mut clients = CLIENTS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(client) = clients.get(&proxy) {
        return Ok(client.clone());
    }
    let builder = crate::tor::proxy_builder_result(
        crate::tor::client_builder()
            .user_agent(concat!("xmrtui/", env!("CARGO_PKG_VERSION")))
            .timeout(REQUEST_TIMEOUT),
    )?;
    let client = builder.build().map_err(|e| format!("price client: {e}"))?;
    clients.insert(proxy, client.clone());
    Ok(client)
}

struct FetchError {
    msg: String,
    retry_after: Option<Duration>,
}

impl FetchError {
    fn plain(msg: impl Into<String>) -> Self {
        Self {
            msg: msg.into(),
            retry_after: None,
        }
    }
}

/// Seconds from a `Retry-After` header. The public API usually sends an
/// integer number of seconds; an unparseable or zero value falls back to
/// the caller's default rather than causing an instant retry.
fn parse_retry_after(value: Option<&str>) -> Option<Duration> {
    value?
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|s| *s > 0)
        .map(Duration::from_secs)
}

async fn get_text_checked(url: &str) -> Result<String, FetchError> {
    let client = http_client().map_err(FetchError::plain)?;
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| FetchError::plain(format!("price: {e}")))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| parse_retry_after(Some(v)));
        return Err(FetchError {
            msg: format!("price: {status}"),
            retry_after,
        });
    }
    crate::read_text_limited(resp, crate::MAX_HTTP_BODY_JSON)
        .await
        .map_err(|e| FetchError::plain(format!("price: {e}")))
}

async fn get_text(url: &str) -> Result<String, String> {
    get_text_checked(url).await.map_err(|e| e.msg)
}

fn coingecko_cooldown_remaining(now: Instant) -> Option<Duration> {
    let guard = GECKO_COOLDOWN_UNTIL
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard
        .and_then(|until| until.checked_duration_since(now))
        .filter(|d| !d.is_zero())
}

fn set_coingecko_cooldown(wait: Duration) {
    let wait = wait.min(GECKO_MAX_COOLDOWN);
    let until = Instant::now() + wait;
    let mut guard = GECKO_COOLDOWN_UNTIL
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if guard.is_none_or(|cur| until > cur) {
        *guard = Some(until);
    }
}

/// Kraken's public ticker pair for an XMR/fiat fallback quote. Kraken is
/// the backup when CoinGecko is rate-limited or unreachable; it quotes XMR
/// directly in USD and EUR.
fn kraken_pair(ticker: &str, currency: &str) -> Option<&'static str> {
    match (
        ticker.trim().to_ascii_lowercase().as_str(),
        currency.trim().to_ascii_lowercase().as_str(),
    ) {
        ("xmr", "usd") => Some("XMRUSD"),
        ("xmr", "eur") => Some("XMREUR"),
        _ => None,
    }
}

async fn fetch_coingecko_quote(id: &str, currency: &str) -> Result<f64, FetchError> {
    let url =
        format!("https://api.coingecko.com/api/v3/simple/price?ids={id}&vs_currencies={currency}");
    let body = get_text_checked(&url).await?;
    parse_id(&body, id, currency).map_err(FetchError::plain)
}

async fn fetch_kraken_quote(pair: &str) -> Result<f64, String> {
    let url = format!("https://api.kraken.com/0/public/Ticker?pair={pair}");
    let body = get_text(&url).await?;
    parse_kraken_ticker(&body)
}

/// Currencies with no direct CoinGecko pair, crossed through USD via
/// open.er-api.com's free rates table.
fn needs_usd_cross(currency: &str) -> bool {
    matches!(currency, "pyg")
}

fn fx_cache_path() -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xmrtui")
        .join("fx-cache")
}

fn render_fx_cache(at: u64, rates: &HashMap<String, f64>) -> String {
    let mut rows: Vec<(&str, f64)> = rates.iter().map(|(k, &v)| (k.as_str(), v)).collect();
    rows.sort_by_key(|(k, _)| *k);
    let mut out = format!("at\t{at}\n");
    for (code, rate) in rows {
        let _ = writeln!(out, "{code}\t{rate}");
    }
    out
}

fn parse_fx_cache(text: &str) -> Option<(u64, HashMap<String, f64>)> {
    let mut lines = text.lines();
    let header = lines.next()?;
    let (tag, ts) = header.split_once('\t')?;
    if tag != "at" {
        return None;
    }
    let at = ts.parse::<u64>().ok()?;
    let mut rates = HashMap::new();
    for line in lines {
        let Some((code, val)) = line.split_once('\t') else {
            continue;
        };
        let Some(cur) = currency(code) else {
            continue;
        };
        let Ok(rate) = val.parse::<f64>() else {
            continue;
        };
        if rate.is_finite() && rate > 0.0 {
            rates.insert(cur.to_string(), rate);
        }
    }
    (!rates.is_empty()).then_some((at, rates))
}

fn remember_fx_table(at: u64, rates: &HashMap<String, f64>) {
    let path = fx_cache_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = crate::write_atomic(&path, render_fx_cache(at, rates).as_bytes(), false);
}

fn load_fx_cache_from_disk() -> Option<FxTable> {
    let text = std::fs::read_to_string(fx_cache_path()).ok()?;
    let (at, rates) = parse_fx_cache(&text)?;
    let age = now_unix().saturating_sub(at);
    let fetched = Instant::now()
        .checked_sub(Duration::from_secs(age.min(FX_CACHE_TTL.as_secs() * 2)))
        .unwrap_or_else(Instant::now);
    Some(FxTable { rates, fetched })
}

/// Synchronous lookup of a cached USD→`code` FX rate from memory or disk.
/// Never touches the network.
pub fn cached_fx_rate(code: &str) -> Option<f64> {
    let cur = currency(code)?;
    if cur == "usd" {
        return Some(1.0);
    }
    let cell = FX_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = load_fx_cache_from_disk();
    }
    guard.as_ref().and_then(|t| t.rates.get(cur).copied())
}

async fn fetch_usd_fx_table() -> Result<HashMap<String, f64>, String> {
    let cell = FX_CACHE.get_or_init(|| Mutex::new(None));
    {
        let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = load_fx_cache_from_disk();
        }
        if let Some(table) = guard.as_ref() {
            if table.fetched.elapsed() < FX_CACHE_TTL {
                return Ok(table.rates.clone());
            }
        }
    }
    let body = get_text_checked("https://open.er-api.com/v6/latest/USD")
        .await
        .map_err(|e| e.msg)?;
    let rates = parse_usd_cross_table(&body)?;
    let now = now_unix();
    remember_fx_table(now, &rates);
    *cell.lock().unwrap_or_else(|e| e.into_inner()) = Some(FxTable {
        rates: rates.clone(),
        fetched: Instant::now(),
    });
    Ok(rates)
}

async fn fetch_usd_cross(currency: &str) -> Result<f64, String> {
    let cur = currency.trim().to_ascii_lowercase();
    if cur == "usd" {
        return Ok(1.0);
    }
    let rates = fetch_usd_fx_table().await?;
    rates
        .get(&cur)
        .copied()
        .filter(|r| r.is_finite() && *r > 0.0)
        .ok_or_else(|| {
            format!(
                "price: no {} usd cross rate in the answer",
                cur.to_uppercase()
            )
        })
}

/// Quote one coin directly in `currency` from CoinGecko (or 1.0 immediately
/// for USD stablecoins quoted in USD). XMR/USD and XMR/EUR fall back to Kraken
/// when CoinGecko fails, so a rate limit or outage does not blank the title.
async fn direct_quote(ticker: &str, currency: &str) -> Result<Price, String> {
    if is_usd_stablecoin(ticker) && currency == "usd" {
        return Ok(Price {
            currency: currency.to_string(),
            per_xmr: 1.0,
            at: now_unix(),
        });
    }
    let id = coingecko_id(ticker)
        .ok_or_else(|| format!("no fiat price feed for {}", ticker.to_uppercase()))?;
    let cache = RATE_CACHE.get_or_init(|| Mutex::new(RateCache::default()));
    let now = Instant::now();
    if let Some(hit) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(ticker, currency, now)
    {
        return Ok(hit);
    }
    let cooling = coingecko_cooldown_remaining(now);
    let gecko = if let Some(remaining) = cooling {
        Err(FetchError::plain(format!(
            "price: coingecko cooling down ({}s)",
            remaining.as_secs().max(1)
        )))
    } else {
        fetch_coingecko_quote(id, currency).await
    };
    let rate = match gecko {
        Ok(rate) => rate,
        Err(gecko_err) => {
            if cooling.is_none() {
                set_coingecko_cooldown(gecko_err.retry_after.unwrap_or(GECKO_COOLDOWN));
            }
            match kraken_pair(ticker, currency) {
                Some(pair) => fetch_kraken_quote(pair)
                    .await
                    .map_err(|kraken_err| format!("{}; fallback: {kraken_err}", gecko_err.msg))?,
                None if ticker == "xmr" => {
                    let usd = fetch_kraken_quote("XMRUSD").await.map_err(|kraken_err| {
                        format!("{}; fallback: {kraken_err}", gecko_err.msg)
                    })?;
                    let cross = fetch_usd_cross(currency)
                        .await
                        .map_err(|cross_err| format!("{}; cross: {cross_err}", gecko_err.msg))?;
                    usd * cross
                }
                None => return Err(gecko_err.msg),
            }
        }
    };
    let price = Price {
        currency: currency.to_string(),
        per_xmr: rate,
        at: now_unix(),
    };
    cache.lock().unwrap_or_else(|e| e.into_inner()).put(
        ticker,
        &price.currency,
        price.clone(),
        Instant::now(),
    );
    Ok(price)
}

include!("price_parts/01.rs");

#[cfg(test)]
#[path = "price_tests.rs"]
mod tests;
