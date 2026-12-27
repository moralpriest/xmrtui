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

/// Quote through a USD cross rate: `COIN/CUR = COIN/USD * USD/CUR`.
/// Runs the USD quote and FX table lookup in parallel on a cold cache;
/// once both are warm, switching to any of the 51 currencies resolves in
/// 0 ms with 0 network requests.
async fn cross_quote(ticker: &str, currency: &str) -> Result<Price, String> {
    let cache = RATE_CACHE.get_or_init(|| Mutex::new(RateCache::default()));
    let now = Instant::now();
    if let Some(hit) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(ticker, currency, now)
    {
        return Ok(hit);
    }
    let (usd_res, cross_res) = tokio::join!(direct_quote(ticker, "usd"), fetch_usd_cross(currency));
    let usd = usd_res?;
    let cross = cross_res?;
    let price = Price {
        currency: currency.to_string(),
        per_xmr: usd.per_xmr * cross,
        at: usd.at,
    };
    cache.lock().unwrap_or_else(|e| e.into_inner()).put(
        ticker,
        &price.currency,
        price.clone(),
        Instant::now(),
    );
    Ok(price)
}

/// Quote one coin in `currency` from CoinGecko (or 1.0 immediately for USD
/// stablecoins quoted in USD). XMR/USD and XMR/EUR fall back to Kraken when
/// CoinGecko fails, so a rate limit or outage does not blank the title.
/// Non-USD XMR quotes cross the cached USD quote through the cached
/// `open.er-api.com` FX table so switching across all 51 currencies needs
/// zero extra network requests once warm.
///
/// Successful network quotes are cached in-process for five minutes
/// (`CACHE_TTL` / [`POLL_SECS`]), so the title poll, a send-form conversion
/// and a swap lookup for the same pair do not each spend a request. An
/// expired entry is refreshed; a failed refresh returns an error rather than
/// silently pretending an old rate is new, which lets the caller keep its own
/// aged quote and back off.
pub async fn quote(ticker: &str, currency: &str) -> Result<Price, String> {
    let ticker = ticker.trim().to_ascii_lowercase();
    let currency = self::currency(currency)
        .ok_or_else(|| format!("unsupported currency: {}", currency.trim()))?
        .to_string();
    if currency != "usd" && (ticker == "xmr" || needs_usd_cross(&currency)) {
        return cross_quote(&ticker, &currency).await;
    }
    direct_quote(&ticker, &currency).await
}

/// [`quote`] reduced to the rate alone.
pub async fn rate_for(ticker: &str, currency: &str) -> Result<f64, String> {
    quote(ticker, currency).await.map(|p| p.per_xmr)
}

/// Quote one currency from CoinGecko.
pub async fn rate(currency: &str) -> Result<f64, String> {
    rate_for("xmr", currency).await
}

fn price_cache_path() -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xmrtui")
        .join("price-cache")
}

/// The last successful XMR quote for `currency` remembered on disk, if
/// any. Used to paint the title immediately on the next launch or when
/// switching back to a currency instead of leaving it blank until the
/// first network answer arrives.
pub fn cached_quote(code: &str) -> Option<Price> {
    let cur = currency(code)?;
    let rows = std::fs::read_to_string(price_cache_path())
        .ok()
        .map(|text| parse_cached(&text))
        .unwrap_or_default();
    let direct = rows
        .iter()
        .find(|p| p.currency.eq_ignore_ascii_case(cur))
        .cloned();
    if cur == "usd" {
        return direct;
    }
    let derived = rows
        .iter()
        .find(|p| p.currency.eq_ignore_ascii_case("usd"))
        .and_then(|usd| {
            let fx = cached_fx_rate(cur)?;
            let per_xmr = usd.per_xmr * fx;
            (per_xmr.is_finite() && per_xmr > 0.0).then(|| Price {
                currency: cur.to_string(),
                per_xmr,
                at: usd.at,
            })
        });
    match (direct, derived) {
        (Some(d), Some(c)) => Some(if c.at >= d.at { c } else { d }),
        (Some(d), None) => Some(d),
        (None, Some(c)) => Some(c),
        (None, None) => None,
    }
}

/// Remember one successful XMR quote across launches. The file holds only
/// public rates and times, not wallet data.
pub fn remember_quote(quote: &Price) {
    let Some(cur) = currency(&quote.currency) else {
        return;
    };
    if !quote.per_xmr.is_finite() || quote.per_xmr <= 0.0 || quote.at == 0 {
        return;
    }
    let path = price_cache_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut rows = std::fs::read_to_string(&path)
        .map(|text| parse_cached(&text))
        .unwrap_or_default();
    rows.retain(|p| !p.currency.eq_ignore_ascii_case(cur));
    rows.push(Price {
        currency: cur.to_string(),
        per_xmr: quote.per_xmr,
        at: quote.at,
    });
    rows.sort_by(|a, b| a.currency.cmp(&b.currency));
    rows.truncate(MAX_CACHED_QUOTES);
    let _ = crate::write_atomic(&path, render_cached(&rows).as_bytes(), false);
}

fn parse_cached(text: &str) -> Vec<Price> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut cols = line.split('\t');
        let (Some(code), Some(rate), Some(at), None) =
            (cols.next(), cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        let Some(cur) = currency(code) else {
            continue;
        };
        let Ok(per_xmr) = rate.parse::<f64>() else {
            continue;
        };
        let Ok(at) = at.parse::<u64>() else {
            continue;
        };
        if per_xmr.is_finite() && per_xmr > 0.0 && at > 0 {
            out.push(Price {
                currency: cur.to_string(),
                per_xmr,
                at,
            });
        }
    }
    out
}

fn render_cached(rows: &[Price]) -> String {
    let mut out = String::new();
    for p in rows {
        let _ = writeln!(out, "{}\t{}\t{}", p.currency, p.per_xmr, p.at);
    }
    out
}

/// A run of historical XMR/fiat prices, one fetch covering a whole
/// wallet history. Timestamps are Unix seconds, sorted ascending.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HistSeries {
    /// Currency the points are quoted in, lowercase (`usd`, `eur`).
    pub currency: String,
    /// The range the series was fetched for, Unix seconds.
    pub from: u64,
    pub to: u64,
    /// `(Unix seconds, fiat units per 1 XMR)`.
    pub points: Vec<(u64, f64)>,
}

impl HistSeries {
    /// Whether this series is for `currency` and spans a wider range
    /// than `from..=to`: a series that only covers half the list would
    /// leave the oldest rows blank forever.
    pub fn covers(&self, currency: &str, from: u64, to: u64) -> bool {
        self.currency.eq_ignore_ascii_case(currency) && self.from <= from && self.to >= to
    }

    /// The rate at or nearest to `at`, never more than two days away.
    /// `None` is an honest "no price for that block" — the screen must
    /// render blank rather than zero or the nearest week-old rate.
    pub fn rate_at(&self, at: u64) -> Option<f64> {
        if at == 0 || self.points.is_empty() {
            return None;
        }
        let i = self.points.partition_point(|(t, _)| *t <= at);
        let before = i.checked_sub(1).and_then(|j| self.points.get(j));
        let after = self.points.get(i);
        let nearest = match (before, after) {
            (Some(a), Some(b)) => {
                if at - a.0 <= b.0 - at {
                    Some(a)
                } else {
                    Some(b)
                }
            }
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }?;
        let gap = at.abs_diff(nearest.0);
        (gap <= 2 * 86_400 && nearest.1.is_finite() && nearest.1 > 0.0).then_some(nearest.1)
    }
}

/// Scale every `(timestamp, rate)` point by `factor`, dropping non-finite
/// or non-positive results.
fn scale_series(points: Vec<(u64, f64)>, factor: f64) -> Vec<(u64, f64)> {
    if !factor.is_finite() || factor <= 0.0 {
        return Vec::new();
    }
    points
        .into_iter()
        .filter_map(|(t, r)| {
            let scaled = r * factor;
            (scaled.is_finite() && scaled > 0.0).then_some((t, scaled))
        })
        .collect()
}

fn usd_hist_cache_path() -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xmrtui")
        .join("price-history-usd")
}

fn render_hist_cache(series: &HistSeries) -> String {
    let mut out = format!("range\t{}\t{}\n", series.from, series.to);
    for (t, r) in &series.points {
        let _ = writeln!(out, "{t}\t{r}");
    }
    out
}

fn parse_hist_cache(text: &str) -> Option<HistSeries> {
    let mut lines = text.lines();
    let header = lines.next()?;
    let mut hcols = header.split('\t');
    let (Some("range"), Some(f), Some(t), None) =
        (hcols.next(), hcols.next(), hcols.next(), hcols.next())
    else {
        return None;
    };
    let from = f.parse::<u64>().ok()?;
    let to = t.parse::<u64>().ok()?;
    let mut points = Vec::new();
    for line in lines {
        let Some((ts, val)) = line.split_once('\t') else {
            continue;
        };
        let (Ok(ts), Ok(rate)) = (ts.parse::<u64>(), val.parse::<f64>()) else {
            continue;
        };
        if ts > 0 && rate.is_finite() && rate > 0.0 {
            points.push((ts, rate));
        }
    }
    points.sort_by_key(|(ts, _)| *ts);
    points.dedup_by_key(|(ts, _)| *ts);
    (!points.is_empty()).then_some(HistSeries {
        currency: "usd".to_string(),
        from,
        to,
        points,
    })
}

fn remember_usd_hist(from: u64, to: u64, points: &[(u64, f64)]) {
    if points.is_empty() {
        return;
    }
    let cell = USD_HIST_CACHE.get_or_init(|| Mutex::new(None));
    let merged = {
        let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
        let mut pts = points.to_vec();
        let (mut lo, mut hi) = (from, to);
        if let Some(prev) = guard.as_ref() {
            lo = lo.min(prev.from);
            hi = hi.max(prev.to);
            pts.extend_from_slice(&prev.points);
        }
        pts.sort_by_key(|(t, _)| *t);
        pts.dedup_by_key(|(t, _)| *t);
        let series = HistSeries {
            currency: "usd".to_string(),
            from: lo,
            to: hi,
            points: pts,
        };
        *guard = Some(series.clone());
        series
    };
    let path = usd_hist_cache_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = crate::write_atomic(&path, render_hist_cache(&merged).as_bytes(), false);
}

fn cached_usd_hist(from: u64, to: u64) -> Option<HistSeries> {
    let cell = USD_HIST_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        if let Ok(text) = std::fs::read_to_string(usd_hist_cache_path()) {
            *guard = parse_hist_cache(&text);
        }
    }
    guard
        .as_ref()
        .filter(|s| s.covers("usd", from, to) && !s.points.is_empty())
        .cloned()
}

/// Synchronously derive a historical series for any of the 51 supported
/// currencies from the cached USD base history + cached FX table.
/// Returns `None` if either cache is cold; never touches the network.
pub fn cached_historical_series(code: &str, from: u64, to: u64) -> Option<HistSeries> {
    let cur = currency(code)?;
    let usd = cached_usd_hist(from, to)?;
    if cur == "usd" {
        return Some(usd);
    }
    let cross = cached_fx_rate(cur)?;
    let points = scale_series(usd.points, cross);
    (!points.is_empty()).then_some(HistSeries {
        currency: cur.to_string(),
        from: usd.from,
        to: usd.to,
        points,
    })
}

async fn usd_historical_series(from: u64, to: u64) -> Result<Vec<(u64, f64)>, String> {
    let from = from.min(to);
    let to = to.max(from);
    if let Some(hit) = cached_usd_hist(from, to) {
        return Ok(hit.points);
    }
    let points = historical_series_direct("usd", from, to).await?;
    remember_usd_hist(from, to, &points);
    Ok(points)
}

/// Historical XMR price points in `code` (a currency code like `usd`)
/// between `from` and `to` (Unix seconds). Uses the shared USD base series
/// (CoinGecko 365-day range + Kraken daily OHLC fallback, cached in memory
/// and on disk) crossed through the cached `open.er-api.com` FX table in
/// parallel, so switching between any of the 51 currencies once warm takes
/// 0 network requests.
pub async fn historical_series(code: &str, from: u64, to: u64) -> Result<Vec<(u64, f64)>, String> {
    let cur = code.to_ascii_lowercase();
    if currency(&cur).is_none() {
        return Err(format!("price: unknown currency {cur}"));
    }
    if cur == "usd" {
        return usd_historical_series(from, to).await;
    }
    let (usd_res, cross_res) = tokio::join!(usd_historical_series(from, to), fetch_usd_cross(&cur));
    let usd_points = usd_res?;
    if usd_points.is_empty() {
        return Ok(Vec::new());
    }
    let cross = cross_res?;
    Ok(scale_series(usd_points, cross))
}

async fn historical_series_direct(
    cur: &str,
    from: u64,
    to: u64,
) -> Result<Vec<(u64, f64)>, String> {
    let from = from.min(to);
    let to = to.max(from);
    let cutoff = now_unix().saturating_sub(HISTORY_MAX_AGE_DAYS * 86_400);
    let gecko_from = from.max(cutoff);
    let mut first_err = None;
    let mut points = Vec::new();
    if gecko_from <= to {
        if let Some(remaining) = coingecko_cooldown_remaining(Instant::now()) {
            first_err = Some(format!(
                "price: coingecko cooling down ({}s)",
                remaining.as_secs().max(1)
            ));
        } else {
            let url = format!(
                "https://api.coingecko.com/api/v3/coins/monero/market_chart/range?vs_currency={cur}&from={gecko_from}&to={to}"
            );
            match get_text_checked(&url).await {
                Ok(body) => match parse_range(&body) {
                    Ok(pts) => points = pts,
                    Err(e) => first_err = Some(e),
                },
                Err(e) => {
                    set_coingecko_cooldown(e.retry_after.unwrap_or(GECKO_COOLDOWN));
                    first_err = Some(e.msg);
                }
            }
        }
    }
    if points.is_empty() || from < cutoff {
        let fallback = if let Some(pair) = kraken_pair("xmr", cur) {
            kraken_ohlc(pair, from, to).await
        } else {
            match kraken_ohlc("XMRUSD", from, to).await {
                Ok(usd_pts) => match fetch_usd_cross(cur).await {
                    Ok(cross) => Ok(scale_series(usd_pts, cross)),
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            }
        };
        match fallback {
            Ok(mut older) => {
                if let Some(&(earliest, _)) = points.first() {
                    older.retain(|(t, _)| *t < earliest);
                }
                points.append(&mut older);
                points.sort_by_key(|(t, _)| *t);
                points.dedup_by_key(|(t, _)| *t);
            }
            Err(e) => {
                if points.is_empty() && first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
    }
    if points.is_empty() {
        if let Some(e) = first_err {
            return Err(e);
        }
        // Older history the public sources cannot serve: an empty answer
        // is cached by the caller so rows stay blank without retries.
        return Ok(Vec::new());
    }
    Ok(points)
}

async fn kraken_ohlc(pair: &str, from: u64, to: u64) -> Result<Vec<(u64, f64)>, String> {
    let url =
        format!("https://api.kraken.com/0/public/OHLC?pair={pair}&interval=1440&since={from}");
    let body = get_text(&url).await?;
    parse_kraken_ohlc(&body, from, to)
}

/// Read Kraken's public `Ticker` answer: `result.<pair>.c[0]` is the last
/// trade price (a decimal string).
pub fn parse_kraken_ticker(body: &str) -> Result<f64, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("price json: {e}"))?;
    if let Some(errs) = v.get("error").and_then(|e| e.as_array()) {
        if let Some(first) = errs.first() {
            return Err(format!("kraken: {first}"));
        }
    }
    let result = v
        .get("result")
        .and_then(|r| r.as_object())
        .ok_or_else(|| "price: no kraken result".to_string())?;
    let close = result
        .values()
        .find_map(|t| {
            t.get("c")
                .and_then(|c| c.as_array())
                .and_then(|c| c.first())
        })
        .and_then(|r| r.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|r| r.is_finite() && *r > 0.0)
        .ok_or_else(|| "price: no kraken rate in the answer".to_string())?;
    Ok(close)
}

/// Read Kraken's daily OHLC rows into `(unix, close)` points inside the
/// requested range. Rows are `[time, open, high, low, close, vwap, …]`.
pub fn parse_kraken_ohlc(body: &str, from: u64, to: u64) -> Result<Vec<(u64, f64)>, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("price json: {e}"))?;
    if let Some(errs) = v.get("error").and_then(|e| e.as_array()) {
        if let Some(first) = errs.first() {
            return Err(format!("kraken: {first}"));
        }
    }
    let result = v
        .get("result")
        .and_then(|r| r.as_object())
        .ok_or_else(|| "price: no kraken history".to_string())?;
    let mut out = Vec::new();
    for rows in result.values().filter_map(|r| r.as_array()) {
        for row in rows {
            let Some(t) = row.get(0).and_then(|x| x.as_u64()) else {
                continue;
            };
            if t < from || t > to {
                continue;
            }
            let Some(rate) = row.get(4).and_then(|x| {
                x.as_str()
                    .and_then(|s| s.parse::<f64>().ok())
                    .or_else(|| x.as_f64())
            }) else {
                continue;
            };
            if rate.is_finite() && rate > 0.0 {
                out.push((t, rate));
            }
        }
    }
    if out.is_empty() {
        return Err("price: no kraken history in the answer".to_string());
    }
    out.sort_by_key(|(t, _)| *t);
    out.dedup_by_key(|(t, _)| *t);
    Ok(out)
}

/// Pull `{"prices":[[ms,rate],…]}` apart. Split out so the parsing can be
/// tested without a network or an API key.
pub fn parse_range(body: &str) -> Result<Vec<(u64, f64)>, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("price json: {e}"))?;
    let mut out = Vec::new();
    for p in v
        .get("prices")
        .and_then(|a| a.as_array())
        .into_iter()
        .flatten()
    {
        let (Some(ms), Some(rate)) = (
            p.get(0).and_then(|x| x.as_f64()),
            p.get(1).and_then(|x| x.as_f64()),
        ) else {
            continue;
        };
        if ms > 0.0 && rate.is_finite() && rate > 0.0 {
            out.push(((ms / 1000.0) as u64, rate));
        }
    }
    if out.is_empty() {
        return Err("price: no history in the answer".to_string());
    }
    out.sort_by_key(|(t, _)| *t);
    Ok(out)
}

/// Pull `{"<id>":{"<currency>":123.4}}` apart.
pub fn parse_id(body: &str, id: &str, currency: &str) -> Result<f64, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("price json: {e}"))?;
    v.get(id)
        .and_then(|m| m.get(currency))
        .and_then(|r| r.as_f64())
        .filter(|r| r.is_finite() && *r > 0.0)
        .ok_or_else(|| format!("price: no {currency} rate in the answer"))
}

/// Pull `{"monero":{"usd":123.4}}` apart. Split out so the parsing can be
/// tested without a network or an API key.
pub fn parse(body: &str, currency: &str) -> Result<f64, String> {
    parse_id(body, "monero", currency)
}

/// Pull all supported currencies out of `{"result":"success","rates":{...}}`.
pub fn parse_usd_cross_table(body: &str) -> Result<HashMap<String, f64>, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("price json: {e}"))?;
    if let Some(result) = v.get("result") {
        let status = result.as_str().unwrap_or("malformed");
        if !status.eq_ignore_ascii_case("success") {
            return Err(format!("price: usd cross result {status}"));
        }
    }
    let rates = v
        .get("rates")
        .and_then(|r| r.as_object())
        .ok_or_else(|| "price: no rates table in usd cross answer".to_string())?;
    let mut out = HashMap::with_capacity(CURRENCIES.len());
    for &(code, _, _) in CURRENCIES {
        let upper = code.to_ascii_uppercase();
        if let Some(r) = rates
            .get(&upper)
            .and_then(|v| v.as_f64())
            .filter(|r| r.is_finite() && *r > 0.0)
        {
            out.insert(code.to_string(), r);
        }
    }
    if out.is_empty() {
        return Err("price: no supported rates in usd cross answer".to_string());
    }
    Ok(out)
}

/// Pull `{"result":"success","rates":{"PYG":6215.4}}` apart. Split out so
/// the parsing can be tested without a network or an API key.
pub fn parse_usd_cross(body: &str, currency: &str) -> Result<f64, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("price json: {e}"))?;
    if let Some(result) = v.get("result") {
        let status = result.as_str().unwrap_or("malformed");
        if !status.eq_ignore_ascii_case("success") {
            return Err(format!("price: usd cross result {status}"));
        }
    }
    let code = currency.trim().to_ascii_uppercase();
    v.get("rates")
        .and_then(|r| r.get(&code))
        .and_then(|r| r.as_f64())
        .filter(|r| r.is_finite() && *r > 0.0)
        .ok_or_else(|| format!("price: no {code} usd cross rate in the answer"))
}

fn age_text(secs: u64) -> String {
    match secs {
        s if s < 3_600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3_600),
        s => format!("{}d", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_after_header_is_seconds_and_zero_is_ignored() {
        assert_eq!(
            parse_retry_after(Some("120")),
            Some(Duration::from_secs(120))
        );
        assert_eq!(
            parse_retry_after(Some(" 45 ")),
            Some(Duration::from_secs(45))
        );
        assert_eq!(parse_retry_after(Some("0")), None);
        assert_eq!(
            parse_retry_after(Some("Wed, 21 Oct 2015 07:28:00 GMT")),
            None
        );
        assert_eq!(parse_retry_after(None), None);
    }

    #[test]
    fn a_quote_is_read_out_of_the_answer() {
        let body = r#"{"monero":{"usd":123.4,"eur":110.2}}"#;
        assert_eq!(parse(body, "usd").unwrap(), 123.4);
        assert_eq!(parse(body, "eur").unwrap(), 110.2);
        assert!(parse(body, "gbp").is_err(), "no invented currency");
        assert!(parse(r#"{"monero":{"usd":0}}"#, "usd").is_err(), "zero");
        assert!(parse("not json", "usd").is_err());
        assert_eq!(currency("USD"), Some("usd"));
        assert_eq!(currency("Cad"), Some("cad"), "a code in any case");
        assert_eq!(currency("canadian dollar"), Some("cad"), "or by name");
        assert_eq!(currency("dogecoin"), None);
    }

    /// Every row is reachable and correctly spelled, and the dollar family
    /// does not all print `$`: a CAD rate labelled `$` is a wrong number
    /// with a confident sign in front of it.
    #[test]
    fn each_currency_prints_its_own_prefix() {
        let p = |c: &str| Price {
            currency: c.to_string(),
            per_xmr: 123.4,
            at: 0,
        };
        assert_eq!(p("usd").label(0), "1 XMR ≈ $123.40");
        assert_eq!(p("cad").label(0), "1 XMR ≈ CA$123.40");
        // A code prefix keeps a space: `CHF123.40` reads as one word.
        assert_eq!(p("chf").label(0), "1 XMR ≈ CHF 123.40");
        assert_eq!(name("cad"), "Canadian dollar");
        let mut seen = std::collections::HashSet::new();
        for (code, sym, named) in CURRENCIES {
            assert_eq!(currency(code), Some(*code), "{code} is not accepted");
            assert!(!sym.is_empty(), "{code} has no prefix");
            assert!(!named.is_empty(), "{code} has no name");
            assert!(seen.insert(*code), "{code} is listed twice");
        }
    }

    /// Fresh quotes are just the number; an old one carries its age so
    /// nobody trades on a rate fetched an hour ago.
    #[test]
    fn an_old_quote_says_how_old_it_is() {
        let p = Price {
            currency: "usd".to_string(),
            per_xmr: 123.4,
            at: 1_000,
        };
        assert_eq!(p.label(1_000), "1 XMR ≈ $123.40");
        assert_eq!(p.label(1_000 + STALE_AFTER - 1), "1 XMR ≈ $123.40");
        assert_eq!(p.label(1_000 + STALE_AFTER), "1 XMR ≈ $123.40 (15m)");
        assert_eq!(p.label(1_000 + 3_600), "1 XMR ≈ $123.40 (1h)");
        assert_eq!(
            Price {
                currency: "eur".to_string(),
                per_xmr: 110.2,
                at: 0
            }
            .label(2 * 86_400),
            "1 XMR ≈ €110.20 (2d)"
        );
    }

    /// The hero balance is priced at the same rate as the title, so the
    /// two can never disagree; and both say when the rate is old.
    #[test]
    fn a_balance_is_worth_what_the_rate_says() {
        let p = Price {
            currency: "usd".to_string(),
            per_xmr: 100.0,
            at: 1_000,
        };
        assert_eq!(p.amount_label(PICO, 1_000), "≈ $100.00");
        assert_eq!(p.amount_label(0, 1_000), "≈ $0.00");
        // 12.345678 XMR at $100 is $1,234.56, grouped and rounded once.
        assert_eq!(p.amount_label(12_345_678_000_000, 1_000), "≈ $1,234.57");
        assert_eq!(p.amount_label(PICO, 1_000 + STALE_AFTER), "≈ $100.00 (15m)");
        // A row figure carries no `≈` and no age: the card head is where
        // the quote is described, and a suffix on every row is noise.
        assert_eq!(p.value(PICO), "$100.00");
        assert_eq!(p.value(500_000_000_000), "$50.00");
        assert_eq!(
            Price {
                currency: "cad".to_string(),
                per_xmr: 100.0,
                at: 0
            }
            .value(1_500_000_000_000),
            "CA$150.00"
        );
        assert_eq!(money(0.0), "0.00");
    }

    /// A typed fiat amount converts at the quote; a plain number is
    /// XMR untouched; anything ambiguous is refused rather than
    /// guessed — `$50` read as 50 XMR is the expensive typo this
    /// exists to prevent.
    #[test]
    fn a_fiat_amount_converts_at_the_quote() {
        let p = Price {
            currency: "usd".to_string(),
            per_xmr: 100.0,
            at: 1_000,
        };
        assert_eq!(p.parse_amount("0.5").unwrap(), 500_000_000_000);
        assert_eq!(p.parse_amount("$50").unwrap(), 500_000_000_000);
        assert_eq!(p.parse_amount("$ 50").unwrap(), 500_000_000_000);
        assert_eq!(p.parse_amount("50 USD").unwrap(), 500_000_000_000);
        assert_eq!(p.parse_amount("10 us").unwrap(), 100_000_000_000);
        assert_eq!(p.parse_amount("10us").unwrap(), 100_000_000_000);
        assert_eq!(detect_currency("10 us"), Some("usd"));
        assert_eq!(detect_currency("10 cad"), Some("cad"));
        assert!(Price::looks_fiat("10 us"));
        assert_eq!(p.parse_amount("50usd").unwrap(), 500_000_000_000);
        assert_eq!(p.parse_amount("$1,250.50").unwrap(), 12_505_000_000_000);
        // A foreign symbol against a USD quote is not a USD amount.
        assert!(p.parse_amount("€50").is_err());
        assert!(p.parse_amount("$0").is_err());
        assert!(Price::looks_fiat("$50"));
        assert!(Price::looks_fiat("50 EUR"));
        assert!(!Price::looks_fiat("0.5"));
        assert!(!Price::looks_fiat(""));
        // The code-keyed prefix keeps its own space when printed.
        let chf = Price {
            currency: "chf".to_string(),
            per_xmr: 110.0,
            at: 0,
        };
        assert!(chf.parse_amount("CHF 110").is_ok());
        assert!(chf.parse_amount("110 chf").is_ok());
    }

    #[test]
    fn pyg_brl_and_ars_lookup_by_code_name_and_case() {
        for (code, named) in [
            ("pyg", "Paraguayan guarani"),
            ("brl", "Brazilian real"),
            ("ars", "Argentine peso"),
        ] {
            assert_eq!(currency(code), Some(code));
            assert_eq!(currency(&code.to_uppercase()), Some(code));
            assert_eq!(currency(named), Some(code));
            assert_eq!(currency(&named.to_uppercase()), Some(code));
        }
        assert_eq!(currency("PyG"), Some("pyg"));
        assert_eq!(currency("BRL"), Some("brl"));
        assert_eq!(currency("ArS"), Some("ars"));

        let p = |c: &str| Price {
            currency: c.to_string(),
            per_xmr: 123.4,
            at: 0,
        };
        assert_eq!(p("pyg").label(0), "1 XMR ≈ ₲123.40");
        assert_eq!(p("brl").label(0), "1 XMR ≈ R$123.40");
        assert_eq!(p("ars").label(0), "1 XMR ≈ AR$123.40");
    }

    #[test]
    fn pyg_brl_and_ars_amounts_parse_and_are_detected() {
        let p = |c: &str| Price {
            currency: c.to_string(),
            per_xmr: 100.0,
            at: 0,
        };
        let pyg = p("pyg");
        assert_eq!(pyg.parse_amount("₲50").unwrap(), 500_000_000_000);
        assert_eq!(pyg.parse_amount("₲ 50").unwrap(), 500_000_000_000);
        assert_eq!(pyg.parse_amount("50 PYG").unwrap(), 500_000_000_000);
        assert_eq!(pyg.parse_amount("PYG 50").unwrap(), 500_000_000_000);
        assert_eq!(detect_currency("₲50"), Some("pyg"));
        assert_eq!(detect_currency("50 PYG"), Some("pyg"));
        assert!(Price::looks_fiat("₲50"));
        assert!(Price::looks_fiat("50 PYG"));

        let brl = p("brl");
        assert_eq!(brl.parse_amount("R$50").unwrap(), 500_000_000_000);
        assert_eq!(brl.parse_amount("50 brl").unwrap(), 500_000_000_000);
        assert_eq!(detect_currency("R$50"), Some("brl"));
        assert_eq!(detect_currency("50 brl"), Some("brl"));
        assert!(Price::looks_fiat("R$50"));
        assert!(Price::looks_fiat("50 brl"));

        let ars = p("ars");
        assert_eq!(ars.parse_amount("ARS 50").unwrap(), 500_000_000_000);
        assert_eq!(ars.parse_amount("50 ars").unwrap(), 500_000_000_000);
        assert_eq!(detect_currency("ARS 50"), Some("ars"));
        assert_eq!(detect_currency("50 ars"), Some("ars"));
        assert_eq!(detect_currency("AR$50"), Some("ars"));
        assert!(Price::looks_fiat("ARS 50"));
        assert!(Price::looks_fiat("50 ars"));
    }

    #[test]
    fn every_currency_has_a_symbol_and_shared_ones_need_their_code() {
        for (code, sym, _) in CURRENCIES {
            let p = Price {
                currency: code.to_string(),
                per_xmr: 100.0,
                at: 0,
            };
            let marker = parse_symbol(code);
            let typed = if marker.is_empty() {
                format!("50 {code}")
            } else {
                format!("{marker}50")
            };
            if !marker.is_empty()
                && CURRENCIES
                    .iter()
                    .filter(|(_, s, _)| s.trim() == sym.trim())
                    .count()
                    == 1
            {
                assert_eq!(detect_currency(&typed), Some(*code), "{code} via {typed}");
            }
            assert_eq!(
                p.parse_amount(&typed).unwrap(),
                500_000_000_000,
                "{code} via {typed}"
            );
        }
        // Nordic kroner share `kr`; only the code names one of them.
        assert_eq!(detect_currency("kr 50"), None);
        assert_eq!(detect_currency("50 sek"), Some("sek"));
        assert_eq!(detect_currency("50 ISK"), Some("isk"));
        assert_eq!(detect_currency("₨50"), Some("pkr"));
        assert_eq!(detect_currency("৳50"), Some("bdt"));
        assert_eq!(detect_currency("₵50"), Some("ghs"));
        assert_eq!(detect_currency("₴50"), Some("uah"));
        assert_eq!(detect_currency("€50"), Some("eur"));
        assert_eq!(detect_currency("50 cad"), Some("cad"));
        assert_eq!(detect_currency("£50"), Some("gbp"));
        assert_eq!(detect_currency("E£50"), Some("egp"));
        // A bare `R` is display only: it would swallow `Rs50` (rupee)
        // and a plain `r50`.
        assert_eq!(detect_currency("r50"), None);
        assert_eq!(detect_currency("Rs50"), None);
        assert_eq!(detect_currency("R50"), None);
        assert_eq!(detect_currency("50 zar"), Some("zar"));
    }

    #[test]
    fn usd_cross_rates_are_parsed_strictly() {
        let body =
            r#"{"result":"success","base_code":"USD","rates":{"PYG":6215.443238,"BRL":5.1}}"#;
        assert_eq!(parse_usd_cross(body, "pyg").unwrap(), 6215.443238);
        assert_eq!(parse_usd_cross(body, "PYG").unwrap(), 6215.443238);
        assert_eq!(
            parse_usd_cross(r#"{"rates":{"PYG":6215.0}}"#, "pyg").unwrap(),
            6215.0,
            "result may be absent"
        );
        assert!(
            parse_usd_cross(r#"{"result":"success","rates":{}}"#, "PYG").is_err(),
            "missing rate"
        );
        assert!(
            parse_usd_cross(r#"{"result":"success","rates":{"PYG":0}}"#, "PYG").is_err(),
            "zero rate"
        );
        assert!(
            parse_usd_cross(r#"{"result":"success","rates":{"PYG":-1}}"#, "PYG").is_err(),
            "negative rate"
        );
        assert!(
            parse_usd_cross(r#"{"result":"error","rates":{"PYG":6215.0}}"#, "PYG").is_err(),
            "error result"
        );
        assert!(
            parse_usd_cross(
                r#"{"result":"error","error-type":"unsupported-code"}"#,
                "PYG"
            )
            .is_err(),
            "error without rates"
        );
        assert!(
            parse_usd_cross("not json", "PYG").is_err(),
            "malformed json"
        );
    }

    #[test]
    fn scale_series_crosses_usd_points_and_drops_invalid() {
        let pts = vec![(1000, 200.0), (2000, 350.0), (3000, 0.0), (4000, -5.0)];
        let scaled = scale_series(pts, 6000.0);
        assert_eq!(scaled, vec![(1000, 1_200_000.0), (2000, 2_100_000.0)]);
        assert!(scale_series(vec![(1000, 200.0)], 0.0).is_empty());
        assert!(scale_series(vec![(1000, 200.0)], f64::NAN).is_empty());
    }

    #[test]
    fn fx_and_hist_disk_caches_round_trip() {
        let mut rates = HashMap::new();
        rates.insert("pyg".to_string(), 6215.44);
        rates.insert("cad".to_string(), 1.43);
        rates.insert("inr".to_string(), 92.91);
        let text = render_fx_cache(1_798_000_000, &rates);
        let (at, parsed) = parse_fx_cache(&text).expect("fx cache parses");
        assert_eq!(at, 1_798_000_000);
        assert_eq!(parsed.get("pyg"), Some(&6215.44));
        assert_eq!(parsed.get("cad"), Some(&1.43));
        assert_eq!(parsed.get("inr"), Some(&92.91));

        let series = HistSeries {
            currency: "usd".to_string(),
            from: 1000,
            to: 5000,
            points: vec![(1500, 200.0), (3500, 375.0)],
        };
        let htext = render_hist_cache(&series);
        let hparsed = parse_hist_cache(&htext).expect("hist cache parses");
        assert_eq!(hparsed, series);
    }

    #[test]
    fn all_currencies_resolve_synchronously_once_caches_are_warm() {
        let mut rates = HashMap::new();
        for (i, &(code, _, _)) in CURRENCIES.iter().enumerate() {
            rates.insert(code.to_string(), (i as f64) + 1.5);
        }
        *FX_CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(FxTable {
            rates,
            fetched: Instant::now(),
        });
        *USD_HIST_CACHE
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap() = Some(HistSeries {
            currency: "usd".to_string(),
            from: 1000,
            to: 5000,
            points: vec![(2000, 300.0), (4000, 375.0)],
        });

        let start = Instant::now();
        for &(code, _, _) in CURRENCIES {
            let s = cached_historical_series(code, 1500, 4500)
                .unwrap_or_else(|| panic!("missing cached series for {code}"));
            assert_eq!(s.currency, code);
            assert_eq!(s.points.len(), 2);
            assert!(s.rate_at(2000).unwrap() > 0.0);
        }
        assert!(
            start.elapsed() < Duration::from_millis(50),
            "51 currency switches took {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn a_history_series_is_read_and_matched_to_a_time() {
        let body =
            r#"{"prices":[[1704067200000,120.5],[1704153600000,130.0],[1704240000000,125.0]]}"#;
        let pts = parse_range(body).unwrap();
        assert_eq!(pts.len(), 3);
        assert_eq!(pts[0], (1_704_067_200, 120.5));
        let s = HistSeries {
            currency: "usd".to_string(),
            from: 1_704_000_000,
            to: 1_704_300_000,
            points: pts,
        };
        assert_eq!(s.rate_at(1_704_067_200 + 60), Some(120.5), "nearest point");
        assert_eq!(s.rate_at(1_704_153_600), Some(130.0));
        assert_eq!(s.rate_at(0), None, "no time, no price");
        assert_eq!(s.rate_at(1_704_067_200 + 5 * 86_400), None, "too far away");
        assert!(s.covers("usd", 1_704_100_000, 1_704_200_000));
        assert!(
            !s.covers("eur", 1_704_100_000, 1_704_200_000),
            "other currency"
        );
        assert!(
            !s.covers("usd", 1_703_000_000, 1_704_200_000),
            "range not covered"
        );
        assert!(
            parse_range(r#"{"prices":[]}"#).is_err(),
            "empty is an error"
        );
        assert!(parse_range("not json").is_err());
        let skipped = parse_range(r#"{"prices":[[1704067200000,0],[1704153600000,5]]}"#).unwrap();
        assert_eq!(
            skipped,
            vec![(1_704_153_600, 5.0)],
            "zero rates are dropped"
        );
    }

    #[test]
    fn kraken_fallback_answers_are_read_and_range_filtered() {
        assert_eq!(kraken_pair("xmr", "USD"), Some("XMRUSD"));
        assert_eq!(kraken_pair("xmr", "eur"), Some("XMREUR"));
        assert_eq!(kraken_pair("xmr", "cad"), None);
        assert_eq!(kraken_pair("btc", "usd"), None);

        let ticker =
            r#"{"error":[],"result":{"XXMRZUSD":{"a":["355","1","1"],"c":["354.62","0.013"]}}}"#;
        assert_eq!(parse_kraken_ticker(ticker).unwrap(), 354.62);
        assert!(
            parse_kraken_ticker(r#"{"error":["EQuery:Unknown asset pair"],"result":{}}"#).is_err()
        );

        let ohlc = r#"{"error":[],"result":{"XXMRZUSD":[[1704153600,"1","1","1","130.0","1","1","1"],[1704067200,"1","1","1","120.0","1","1","1"],[1704240000,"1","1","1","140.0","1","1","1"]],"last":1704240000}}"#;
        assert_eq!(
            parse_kraken_ohlc(ohlc, 1_704_067_200, 1_704_153_600).unwrap(),
            vec![(1_704_067_200, 120.0), (1_704_153_600, 130.0)]
        );
    }

    #[test]
    fn cached_quotes_round_trip_and_skip_bad_rows() {
        let rows = vec![
            Price {
                currency: "usd".to_string(),
                per_xmr: 354.61,
                at: 1_700_000_000,
            },
            Price {
                currency: "cad".to_string(),
                per_xmr: 480.25,
                at: 1_700_000_005,
            },
        ];
        let text = render_cached(&rows);
        let parsed = parse_cached(&text);
        assert_eq!(parsed, rows);
        let dirty =
            format!("{text}eur\t110.2\tbad\nchf\t0\t12\nnot a row\ngbp\t-1\t12\njpy\tNaN\t12\n");
        assert_eq!(parse_cached(&dirty), rows, "bad cache rows are skipped");
        assert!(parse_cached("").is_empty());
    }

    #[test]
    fn legacy_money_cases_still_hold() {
        assert_eq!(money(0.0), "0.00");
        // Grouping runs after rounding, so a carry across the boundary
        // still gets its comma.
        assert_eq!(money(999.999), "1,000.00");
        assert_eq!(money(1_000_000.0), "1,000,000.00");
        assert_eq!(money(-100.0), "-100.00");
        assert_eq!(money(-1_000.0), "-1,000.00");
        assert_eq!(money(-0.5), "-0.50");
        assert_eq!(money(-1_234_567.89), "-1,234,567.89");
    }

    #[test]
    fn parse_amount_rejects_invalid_quote_rates() {
        for bad in [0.0, -50.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let p = Price {
                currency: "usd".to_string(),
                per_xmr: bad,
                at: 1_000,
            };
            assert!(
                p.parse_amount("$50").is_err(),
                "expected invalid rate {bad} to fail"
            );
        }
    }
}
