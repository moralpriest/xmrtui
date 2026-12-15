//! The XMR/fiat quote the title bar shows.
//!
//! This is a display figure, not money: it is never used to size a send,
//! and a stale or missing rate changes nothing except the label. That is
//! why the poll is silent on failure — a wallet that cannot reach a price
//! API is a wallet that works.

use std::{fmt::Write as _, time::Duration};

use crate::wallet::PICO;

/// How old a quote may be before the label says so. A rate that silently
/// freezes is a rate that gets treated as live.
pub const STALE_AFTER: u64 = 15 * 60;

/// Seconds between polls. CoinGecko's free tier is rate-limited, and a
/// price that moves once a minute is more than a terminal needs.
pub const POLL_SECS: u64 = 5 * 60;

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
        let sym = symbol(&self.currency);
        let body = if let Some(rest) = strip_prefix_ci(text, sym) {
            rest.trim()
        } else if let Some(rest) = strip_suffix_ci(text, &self.currency) {
            rest.trim()
        } else if let Some(rest) = strip_prefix_ci(text, &self.currency) {
            rest.trim()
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
        let sym = symbol(&self.currency);
        let body = if let Some(rest) = strip_prefix_ci(text, sym) {
            rest.trim()
        } else if let Some(rest) = strip_suffix_ci(text, &self.currency) {
            rest.trim()
        } else if let Some(rest) = strip_prefix_ci(text, &self.currency) {
            rest.trim()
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
    let (int, frac) = s.split_once('.').unwrap_or((&s, "00"));
    let mut out = String::with_capacity(s.len() + int.len() / 3);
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
/// Restricted to currencies CoinGecko actually quotes: a code it does not
/// answer for would fail the poll forever, and a silent frozen label is
/// worse than refusing the word. A prefix that is a code rather than a
/// sign carries its own trailing space, so `CHF 1,234.56` does not read
/// as a symbol glued to the digits.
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
    ("pkr", "PKR ", "Pakistani rupee"),
    ("bdt", "BDT ", "Bangladeshi taka"),
    ("lkr", "LKR ", "Sri Lankan rupee"),
    ("idr", "Rp", "Indonesian rupiah"),
    ("myr", "RM", "Malaysian ringgit"),
    ("php", "₱", "Philippine peso"),
    ("thb", "฿", "Thai baht"),
    ("vnd", "₫", "Vietnamese dong"),
    ("ils", "₪", "Israeli shekel"),
    ("aed", "AED ", "UAE dirham"),
    ("sar", "SAR ", "Saudi riyal"),
    ("kwd", "KWD ", "Kuwaiti dinar"),
    ("egp", "EGP ", "Egyptian pound"),
    ("zar", "ZAR ", "South African rand"),
    ("ngn", "₦", "Nigerian naira"),
    ("kes", "KES ", "Kenyan shilling"),
    ("ghs", "GHS ", "Ghanaian cedi"),
    ("brl", "R$", "Brazilian real"),
    ("mxn", "MX$", "Mexican peso"),
    ("ars", "ARS ", "Argentine peso"),
    ("clp", "CLP ", "Chilean peso"),
    ("cop", "COP ", "Colombian peso"),
    ("pen", "PEN ", "Peruvian sol"),
    ("uyu", "UYU ", "Uruguayan peso"),
    ("sek", "SEK ", "Swedish krona"),
    ("nok", "NOK ", "Norwegian krone"),
    ("dkk", "DKK ", "Danish krone"),
    ("isk", "ISK ", "Icelandic króna"),
    ("pln", "PLN ", "Polish złoty"),
    ("czk", "CZK ", "Czech koruna"),
    ("huf", "HUF ", "Hungarian forint"),
    ("ron", "RON ", "Romanian leu"),
    ("bgn", "BGN ", "Bulgarian lev"),
    ("try", "₺", "Turkish lira"),
    ("rub", "₽", "Russian ruble"),
    ("uah", "UAH ", "Ukrainian hryvnia"),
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

/// What people call it, for a toast: `Canadian dollar`, not `cad`.
pub fn name(currency: &str) -> &'static str {
    row(currency).map_or("", |r| r.2)
}

/// Canonical lowercase code, from a code or the currency's own name —
/// `/fiat cad` and `/fiat canadian dollar` both pick CAD. `None` for one
/// we do not quote.
pub fn currency(wanted: &str) -> Option<&'static str> {
    let wanted = wanted.trim();
    CURRENCIES
        .iter()
        .find(|(code, _, name)| {
            code.eq_ignore_ascii_case(wanted) || name.eq_ignore_ascii_case(wanted)
        })
        .map(|(code, _, _)| *code)
}

/// Detect a supported fiat currency code from a typed amount like `20 cad`,
/// `€50`, `CA$20`, `50 EUR`, or `$10`. Longer prefixes (e.g. `CA$`) are checked
/// before single-character symbols (e.g. `$`) so `CA$20` resolves to `cad`.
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
    // Check multi-char symbols (e.g. `CA$`, `A$`, `CN¥`) before single-char symbols (`$`, `¥`).
    for &(code, sym, _) in CURRENCIES {
        let s = sym.trim();
        if s.chars().count() > 1 && strip_prefix_ci(text, s).is_some() {
            return Some(code);
        }
    }
    for &(code, sym, _) in CURRENCIES {
        let s = sym.trim();
        if s.chars().count() == 1 && strip_prefix_ci(text, s).is_some() {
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

/// Quote one coin in `currency` from CoinGecko (or 1.0 immediately for USD
/// stablecoins quoted in USD).
pub async fn rate_for(ticker: &str, currency: &str) -> Result<f64, String> {
    if is_usd_stablecoin(ticker) && currency.eq_ignore_ascii_case("usd") {
        return Ok(1.0);
    }
    let id = coingecko_id(ticker)
        .ok_or_else(|| format!("no fiat price feed for {}", ticker.to_uppercase()))?;
    let currency = currency.to_ascii_lowercase();
    let url =
        format!("https://api.coingecko.com/api/v3/simple/price?ids={id}&vs_currencies={currency}");
    let builder = crate::tor::proxy_builder_result(
        crate::tor::client_builder()
            .user_agent(concat!("xmrtui/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(10)),
    )?;
    let client = builder.build().map_err(|e| format!("price client: {e}"))?;
    let body = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("price: {e}"))?
        .error_for_status()
        .map_err(|e| format!("price: {e}"))?
        .text()
        .await
        .map_err(|e| format!("price: {e}"))?;
    parse_id(&body, id, &currency)
}

/// Quote one currency from CoinGecko. Ten seconds is long enough for a
/// slow mobile connection and short enough that the poll cannot pile up.
pub async fn rate(currency: &str) -> Result<f64, String> {
    rate_for("xmr", currency).await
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

/// Historical XMR price points in `code` (a currency code like `usd`)
/// between `from` and `to`
/// (Unix seconds), from CoinGecko's range endpoint. One request covers
/// the whole activity list, so a wallet with years of history is not
/// one API call per row.
pub async fn historical_series(
    code: &str,
    from: u64,
    to: u64,
) -> Result<Vec<(u64, f64)>, String> {
    let cur = code.to_ascii_lowercase();
    if currency(&cur).is_none() {
        return Err(format!("price: unknown currency {cur}"));
    }
    let from = from.min(to);
    let to = to.max(from);
    let url = format!(
        "https://api.coingecko.com/api/v3/coins/monero/market_chart/range?vs_currency={cur}&from={from}&to={to}"
    );
    let builder = crate::tor::proxy_builder_result(
        crate::tor::client_builder()
            .user_agent(concat!("xmrtui/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(10)),
    )?;
    let client = builder.build().map_err(|e| format!("price client: {e}"))?;
    let body = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("price: {e}"))?
        .error_for_status()
        .map_err(|e| format!("price: {e}"))?
        .text()
        .await
        .map_err(|e| format!("price: {e}"))?;
    parse_range(&body)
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
    fn a_history_series_is_read_and_matched_to_a_time() {
        let body = r#"{"prices":[[1704067200000,120.5],[1704153600000,130.0],[1704240000000,125.0]]}"#;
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
        assert!(!s.covers("eur", 1_704_100_000, 1_704_200_000), "other currency");
        assert!(!s.covers("usd", 1_703_000_000, 1_704_200_000), "range not covered");
        assert!(parse_range(r#"{"prices":[]}"#).is_err(), "empty is an error");
        assert!(parse_range("not json").is_err());
        let skipped = parse_range(r#"{"prices":[[1704067200000,0],[1704153600000,5]]}"#).unwrap();
        assert_eq!(skipped, vec![(1_704_153_600, 5.0)], "zero rates are dropped");
    }

    #[test]
    fn legacy_money_cases_still_hold() {
        assert_eq!(money(0.0), "0.00");
        // Grouping runs after rounding, so a carry across the boundary
        // still gets its comma.
        assert_eq!(money(999.999), "1,000.00");
        assert_eq!(money(1_000_000.0), "1,000,000.00");
    }
}
