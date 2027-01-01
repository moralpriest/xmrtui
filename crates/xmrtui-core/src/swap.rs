//! Instant swaps via the CypherGoat aggregator.
//!
//! One key, many exchanges: `/estimate` ranks every partner's rate and
//! `/swap` is created with the one that was picked. CypherGoat takes no
//! cut of a swap and holds no funds — the exchange named in the quote is
//! the one that gets paid. A created swap carries this build's affiliate
//! code (see [`AFFILIATE`]), which is how a referral earns its share
//! without changing the rate the user is shown.
//!
//! The key is a credential, so it is read from the process environment at run
//! time (`CYPHERGOAT_API_KEY`, `GHOSTSWAP_PUBLIC_KEY`, `GHOSTSWAP_SECRET`)
//! rather than baked into the binary or loaded from an untrusted `./.env`.
//! [`load_key_from_dotenv`] is kept as a backward-compatible no-op.
//!
//! A build can instead point at a relay (see [`RELAY_ENV`]): the relay holds
//! the key and sets the referral, so the client sends neither. The choice is
//! made once, in [`CypherGoat::from_env`].
//!
//! A second rail talks to GhostSwap directly (see [`GhostSwap`]): there the
//! service is the counterparty and holds the deposit while a swap runs, so
//! the custody story is the opposite of the aggregator's. Which rail a
//! quote or a trade belongs to rides on [`Rate::rail`]/[`Trade::rail`] so a
//! status refresh always asks the service that created the trade.

use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use zeroize::Zeroizing;

/// Where swaps are quoted and created. Shared by the TUI and the MCP
/// server so the two can never disagree about the aggregator.
pub const API_BASE: &str = "https://api.cyphergoat.com";

/// The environment variable holding the API key.
pub const KEY_ENV: &str = "CYPHERGOAT_API_KEY";

/// The name this repository's `.env` has used for the same key.
pub const KEY_ENV_ALT: &str = "CypherGoat_API";

/// What the swap screen says when nothing can reach the aggregator.
pub const NO_KEY: &str = "no swap access — set CYPHERGOAT_API_KEY, or XMRTUI_RELAY for a relay";

/// What the caller is told about who takes a cut.
pub const NOTE: &str = "Rates from CypherGoat, a non-custodial aggregator: it adds no fee of its own and holds no funds. The exchange named in the quote handles the swap. XMR-funded swaps add a transparent 2% xmrtui dev fee on top of the deposit amount.";

/// Whether the GhostSwap rail is available. Disabled: GhostSwap does not
/// answer support requests, so the rail is refused everywhere.
pub const GHOSTSWAP_ENABLED: bool = false;

/// What callers are told when they ask for the disabled GhostSwap rail.
pub const GHOST_DISABLED: &str = "ghostswap rail is disabled";

/// Where GhostSwap partner swaps are quoted and created.
pub const GHOST_API_BASE: &str = "https://partners-api.ghostswap.io";

/// The environment variable holding the GhostSwap partner public key.
pub const GHOST_PUBLIC_ENV: &str = "GHOSTSWAP_PUBLIC_KEY";

/// The environment variable holding the GhostSwap partner secret.
pub const GHOST_SECRET_ENV: &str = "GHOSTSWAP_SECRET";

/// What the swap screen says when GhostSwap credentials are missing.
pub const NO_KEY_GHOST: &str =
    "no GhostSwap access — set GHOSTSWAP_PUBLIC_KEY and GHOSTSWAP_SECRET (both are required)";

/// What the caller is told about who takes a cut on the GhostSwap rail.
/// The partner commission is paid at account level out of GhostSwap's own
/// fee, so there is no per-request referral to send — the credentials
/// already say whose account a swap belongs to.
pub const GHOST_NOTE: &str = "Rates from GhostSwap, the direct counterparty: it holds the deposit during the swap, unlike the CypherGoat aggregator which holds nothing. The rate shown is already net of the network fee. XMR-funded swaps add a transparent 2% xmrtui dev fee on top of the deposit amount.";

/// Dev fee in basis points added on top of XMR-funded swaps (200 bps = 2%).
pub const DEV_FEE_BPS: u64 = 200;

/// Monero subaddress receiving the 2% dev fee on XMR-funded swaps.
pub const DEV_FEE_ADDR: &str = "836BwJVgtqrPQ5d78vc3aRGoPR3pgashrL5H9AeX6r64gTtQSQprjKrZ2zzkQX49JWCnJMCrMK2zoHpryS472TgGNShet21";

/// Compute the 2% dev fee in XMR for an XMR-funded swap deposit, rounded to
/// piconero precision (12 decimal places). Returns `0.0` for non-positive or
/// non-finite amounts.
pub fn dev_fee_xmr(amount_from: f64) -> f64 {
    if !amount_from.is_finite() || amount_from <= 0.0 {
        return 0.0;
    }
    let piconero = (amount_from * 1e12).round();
    let fee_piconero = (piconero * (DEV_FEE_BPS as f64) / 10_000.0).round();
    fee_piconero / 1e12
}

/// Given the total XMR amount the user wants to spend (including the 2% dev
/// fee), return the net deposit amount sent to the swap provider so that
/// `net + dev_fee_xmr(net) == total_xmr`.
pub fn net_swap_amount_xmr(total_xmr: f64) -> f64 {
    if !total_xmr.is_finite() || total_xmr <= 0.0 {
        return 0.0;
    }
    let total_piconero = (total_xmr * 1e12).round();
    let net_piconero = (total_piconero * 10_000.0 / (10_000.0 + DEV_FEE_BPS as f64)).round();
    net_piconero / 1e12
}

/// Format the 2% dev fee in XMR as a trimmed decimal string (up to 12
/// decimal places, no trailing zeros) suitable for a send-form row.
pub fn dev_fee_xmr_str(amount_from: f64) -> String {
    uri_amount(dev_fee_xmr(amount_from))
}

/// Floating (market) vs fixed (rate-locked) swap quote mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RateMode {
    #[default]
    Floating,
    Fixed,
}

impl RateMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Floating => "floating",
            Self::Fixed => "fixed",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Floating => "Floating",
            Self::Fixed => "Fixed",
        }
    }

    pub fn is_fixed(&self) -> bool {
        matches!(self, Self::Fixed)
    }

    #[must_use]
    pub fn toggle(self) -> Self {
        match self {
            Self::Floating => Self::Fixed,
            Self::Fixed => Self::Floating,
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "fixed" | "true" | "1" => Self::Fixed,
            _ => Self::Floating,
        }
    }

    pub fn parse_opt(s: Option<&str>) -> Result<Self, String> {
        let v = s.unwrap_or("").trim().to_ascii_lowercase();
        match v.as_str() {
            "" | "floating" | "float" => Ok(Self::Floating),
            "fixed" => Ok(Self::Fixed),
            other => Err(format!(
                "unknown rate mode {other:?} — use floating or fixed"
            )),
        }
    }
}

/// Which service a quote or a trade belongs to. The tag travels with the
/// [`Rate`]/[`Trade`] because a status refresh must ask the service that
/// created the trade, never whichever rail is selected now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rail {
    /// The CypherGoat aggregator: ranked partners, no custody.
    #[default]
    CypherGoat,
    /// GhostSwap directly: one counterparty, holds the deposit mid-swap.
    GhostSwap,
}

impl Rail {
    /// The machine name for output (`cyphergoat`/`ghostswap`).
    pub fn name(&self) -> &'static str {
        match self {
            Self::CypherGoat => "cyphergoat",
            Self::GhostSwap => "ghostswap",
        }
    }

    /// The display name for a screen line.
    pub fn label(&self) -> &'static str {
        match self {
            Self::CypherGoat => "CypherGoat",
            Self::GhostSwap => "GhostSwap",
        }
    }
}

/// Parse a rail choice. Absent or blank is the aggregator — the default
/// every caller had before the direct rails existed — and an unknown word
/// is an error naming it, so a typo cannot silently route a swap.
pub fn parse_rail(s: Option<&str>) -> Result<Rail, String> {
    let v = s.unwrap_or("").trim().to_ascii_lowercase();
    match v.as_str() {
        "" | "cyphergoat" => Ok(Rail::CypherGoat),
        "ghostswap" | "ghost" if GHOSTSWAP_ENABLED => Ok(Rail::GhostSwap),
        "ghostswap" | "ghost" => Err(GHOST_DISABLED.to_string()),
        other => Err(format!(
            "unknown swap rail {other:?} — use cyphergoat"
        )),
    }
}

/// The affiliate code sent with every created swap, so completed swaps
/// pay this project's referral commission. It does not change a quote:
/// the percentage comes out of CypherGoat's own cut, not the user's.
pub const AFFILIATE: &str = "CGE4907244";

/// Overrides [`AFFILIATE`] for a fork or a second deployment.
pub const AFFILIATE_ENV: &str = "CYPHERGOAT_AFFILIATE";

/// A relay in front of the aggregator, as a base URL. When set, requests go
/// there instead of to [`API_BASE`], and this client sends no key and no
/// affiliate: the relay owns both.
///
/// `direct` (or `off`) forces a direct connection, which is what bypasses
/// [`RELAY_DEFAULT`].
pub const RELAY_ENV: &str = "XMRTUI_RELAY";

/// The relay compiled into this build, or empty for none.
///
/// Set so a released wallet swaps out of the box: the relay holds the key
/// and the referral, and the user needs neither. `XMRTUI_RELAY=direct` still
/// bypasses it for anyone with their own key.
pub const RELAY_DEFAULT: &str = "https://swap.cypher-punks.com";

/// The relay to use, if any: [`RELAY_ENV`] when set, else [`RELAY_DEFAULT`].
///
/// A blank value counts as unset, and `direct`/`off`/`none` means no relay
/// even when the build has a default — an escape hatch has to survive being
/// compiled against.
pub fn relay_choice(env: Option<&str>) -> Option<String> {
    let set = env.map(str::trim).unwrap_or("");
    if set.is_empty() {
        return builtin_relay();
    }
    if matches!(set.to_ascii_lowercase().as_str(), "direct" | "off" | "none") {
        return None;
    }
    Some(set.trim_end_matches('/').to_string())
}

fn builtin_relay() -> Option<String> {
    let base = RELAY_DEFAULT.trim().trim_end_matches('/');
    if base.is_empty() {
        None
    } else {
        Some(base.to_string())
    }
}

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
        if let Ok(raw) = std::env::var(name) {
            let raw = Zeroizing::new(raw);
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

/// No-op kept for API compatibility: mutating the process environment from an
/// arbitrary working-directory `.env` file via `std::env::set_var` is unsound
/// in multi-threaded Rust (and a CWD-hijack hazard). Set `CYPHERGOAT_API_KEY`,
/// `GHOSTSWAP_PUBLIC_KEY`, and `GHOSTSWAP_SECRET` in the process environment
/// instead.
pub fn load_key_from_dotenv() {}

/// Network name CypherGoat expects: the lowercase chain id. Coins with a
/// single network use their own ticker; the two with several have to
/// pick one, and these are the ones people mean — Tether on Tron, USDC
/// on Ethereum. Only the default: an [`Asset`] picked from the catalogue
/// carries the network the user actually chose.
pub fn ticker_net(t: &str) -> String {
    match t.to_lowercase().as_str() {
        "usdt" => "tron".to_string(),
        "usdc" => "eth".to_string(),
        other => other.to_string(),
    }
}

/// The ticker GhostSwap expects. Its ids encode the network in the name
/// for multi-chain coins — USDT on Tron is `usdtrx` — where a separate
/// network parameter does not exist. Only that one mapping is
/// documented, so everything else passes through lowercased and the
/// service's own `pair_unsupported` refusal says what it cannot do.
pub fn ghost_ticker(ticker: &str, network: &str) -> String {
    let t = ticker.trim().to_lowercase();
    if t == "usdt" && network.trim().eq_ignore_ascii_case("tron") {
        return "usdtrx".to_string();
    }
    t
}

/// The wallet URI for a deposit address, or the bare address when the
/// chain has no scheme this build can promise.
///
/// Every native coin here has a scanned URI with an amount in its own
/// unit. Tokens do not: a token transfer needs the contract and the
/// token's decimals, and guessing either can send the wrong thing to
/// the right address. For those the QR is the address alone, with the
/// amount printed next to it.
pub fn deposit_uri(ticker: &str, address: &str, amount: f64) -> String {
    let addr = address.trim();
    if addr.is_empty() {
        return String::new();
    }
    match ticker.trim().to_lowercase().as_str() {
        "xmr" => format!("monero:{addr}?tx_amount={}", uri_amount(amount)),
        "eth" => format!("ethereum:{addr}?value={}", wei(amount)),
        "btc" => format!("bitcoin:{addr}?amount={}", uri_amount(amount)),
        "ltc" => format!("litecoin:{addr}?amount={}", uri_amount(amount)),
        "doge" => format!("dogecoin:{addr}?amount={}", uri_amount(amount)),
        "dash" => format!("dash:{addr}?amount={}", uri_amount(amount)),
        "bch" => format!("bitcoincash:{addr}?amount={}", uri_amount(amount)),
        // Stablecoins and every other token, plus chains no scanner here
        // knows: the address is still exactly what the trade says to pay.
        _ => addr.to_string(),
    }
}

/// A coin amount for a URI: 12 decimals covers XMR and leaves every
/// other chain exact, and trailing zeros are dropped so `0.5` does not
/// become `0.500000000000`.
fn uri_amount(amount: f64) -> String {
    if !amount.is_finite() || amount <= 0.0 {
        return "0".to_string();
    }
    let s = format!("{amount:.12}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() {
        "0".to_string()
    } else {
        s.to_string()
    }
}

/// Ethereum's amount is wei, an integer, not a decimal coin amount.
/// Scaled in decimal strings rather than `amount * 1e18` to avoid IEEE-754
/// binary float drift (e.g. `1.15 * 1e18 == 1149999999999999872`).
fn wei(amount: f64) -> String {
    if !amount.is_finite() || amount <= 0.0 {
        return "0".to_string();
    }
    let s = format!("{amount}");
    let (int_part, frac_part) = s.split_once('.').unwrap_or((&s, ""));
    let mut digits = String::with_capacity(int_part.len() + 18);
    digits.push_str(int_part);
    let mut frac_chars = frac_part.chars();
    for _ in 0..18 {
        digits.push(frac_chars.next().unwrap_or('0'));
    }
    // Round half-up if there is a 19th fractional digit >= '5'.
    let round_up = frac_chars.next().is_some_and(|c| c >= '5');
    let mut bytes = digits.into_bytes();
    if round_up {
        let mut carry = true;
        for b in bytes.iter_mut().rev() {
            if !carry {
                break;
            }
            if *b == b'9' {
                *b = b'0';
            } else {
                *b += 1;
                carry = false;
            }
        }
        if carry {
            bytes.insert(0, b'1');
        }
    }
    let scaled = String::from_utf8(bytes).unwrap_or_default();
    let trimmed = scaled.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// One thing CypherGoat can trade, on one chain.
///
/// The network is part of the asset, not a detail of it: `usdt` exists on
/// seven chains, and a swap is only possible on the chain the other side
/// uses. Sending the wrong one is not a cheaper trade, it is a lost one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asset {
    pub ticker: String,
    pub name: String,
    pub network: String,
}

impl Asset {
    fn new(ticker: &str, name: &str, network: &str) -> Self {
        Self {
            ticker: ticker.to_lowercase(),
            name: name.to_string(),
            network: network.to_lowercase(),
        }
    }

    /// What a field shows: the ticker, and the chain when there is a
    /// choice to keep in view.
    pub fn label(&self, multi: bool) -> String {
        let t = self.ticker.to_uppercase();
        if multi {
            format!("{} · {}", t, self.network)
        } else {
            t
        }
    }

    /// Ticker, name or chain, case-insensitively: `tron` should find
    /// Tether, and so should `usdt`.
    pub fn matches(&self, query: &str) -> bool {
        if query.trim().is_empty() {
            return true;
        }
        let q = query.trim().to_lowercase();
        self.ticker.contains(&q) || self.name.to_lowercase().contains(&q) || self.network == q
    }
}

/// The catalogue CypherGoat's own pair picker is built from. Public and
/// unauthenticated, and the only place the full chain list is written
/// down — a chain added there is offerable here with no new build.
pub const COINS_URL: &str = "https://cyphergoat.com/static/coins.json";

/// CypherGoat's official Tor onion mirror for the same asset catalogue.
/// Used when Tor is enabled so the catalogue request stays inside Tor
/// without crossing an exit node.
pub const COINS_URL_ONION: &str =
    "http://cyphergmw4huw7jzhat3misfm5jj2m4nvafockqbj7i5rrlec6mobdid.onion/static/coins.json";

/// Catalogue URL for `mode`: the `.onion` mirror while Tor routes requests,
/// clearnet while Tor is off.
#[must_use]
pub fn coins_url(mode: crate::tor::Mode) -> &'static str {
    match mode {
        crate::tor::Mode::Off => COINS_URL,
        crate::tor::Mode::On | crate::tor::Mode::Only => COINS_URL_ONION,
    }
}

/// Parse that catalogue. Rows are one asset on one chain, so duplicates
/// (the same ticker listed twice for the same chain) collapse and the
/// order is by ticker then chain, which is how the list is browsed.
pub fn parse_assets(json: &str) -> Vec<Asset> {
    let Ok(v) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let Some(rows) = v.as_array() else {
        return Vec::new();
    };
    let mut out: Vec<Asset> = Vec::new();
    for row in rows {
        let a = Asset::new(
            &str_field(row, "ticker"),
            &str_field(row, "name"),
            &str_field(row, "network"),
        );
        if a.ticker.is_empty() || a.network.is_empty() {
            continue;
        }
        if out.contains(&a) {
            continue;
        }
        out.push(a);
    }
    out.sort_by(|a, b| a.ticker.cmp(&b.ticker).then(a.network.cmp(&b.network)));
    out
}

/// The common assets, for when the catalogue cannot be read. Copied from
/// the live list, so a picker still opens on a plane; anything added
/// after that fetch is what the fetch is for.
pub fn builtin_assets() -> Vec<Asset> {
    const TABLE: &[(&str, &str, &str)] = &[
        ("1inch", "1inch", "1inch"),
        ("aave", "Aave", "aave"),
        ("ada", "Cardano", "ada"),
        ("apt", "Aptos", "apt"),
        ("ark", "Ark", "ark"),
        ("arrr", "Pirate Chain", "arrr"),
        ("avax", "Avalanche", "avax"),
        ("ban", "Banano", "banano"),
        ("bat", "Basic Attention Token", "bat"),
        ("bch", "Bitcoin Cash", "bch"),
        ("bnb", "Binance Coin", "bnb"),
        ("btc", "Bitcoin", "btc"),
        ("btc", "Bitcoin", "lightning"),
        ("busd", "Binance USD", "bsc"),
        ("busd", "Binance USD", "eth"),
        ("dai", "Dai", "bsc"),
        ("dai", "Dai", "eth"),
        ("dai", "Dai", "op"),
        ("dai", "Dai", "poly"),
        ("dash", "Dash", "dash"),
        ("dcr", "Decred", "dcr"),
        ("doge", "Dogecoin", "doge"),
        ("dot", "Polkadot", "dot"),
        ("etc", "Ethereum Classic", "etc"),
        ("eth", "Ethereum", "eth"),
        ("firo", "Firo", "firo"),
        ("fusd", "Freedom Dollar", "fusd"),
        ("gusd", "Gemini Dollar", "gusd"),
        ("hbar", "Hedera", "hbar"),
        ("hive", "Hive", "hive"),
        ("leo", "Leo Token", "leo"),
        ("link", "Chainlink", "link"),
        ("ltc", "Litecoin", "ltc"),
        ("paxg", "Paxos Gold", "paxg"),
        ("shib", "Shiba Inu", "shib"),
        ("sol", "Solana", "sol"),
        ("sui", "Sui", "sui"),
        ("tel", "Telcoin", "tel"),
        ("trx", "Tron", "trx"),
        ("tusd", "True USD", "tron"),
        ("tusd", "True USD", "tusd"),
        ("usdc", "USDC Coin", "algo"),
        ("usdc", "USDC Coin", "arb"),
        ("usdc", "USDC Coin", "base"),
        ("usdc", "USDC Coin", "bsc"),
        ("usdc", "USDC Coin", "op"),
        ("usdc", "USDC Coin", "poly"),
        ("usdc", "USDC Coin", "sol"),
        ("usdc", "USDC Coin", "tron"),
        ("usdc", "USDC Coin", "usdc"),
        ("usdt", "Tether USD", "algo"),
        ("usdt", "Tether USD", "arb"),
        ("usdt", "Tether USD", "bsc"),
        ("usdt", "Tether USD", "eth"),
        ("usdt", "Tether USD", "poly"),
        ("usdt", "Tether USD", "sol"),
        ("usdt", "Tether USD", "tron"),
        ("wbtc", "Wrapped Bitcoin", "wbtc"),
        ("wow", "Wownero", "wow"),
        ("xmr", "Monero", "xmr"),
        ("xno", "Nano", "xno"),
        ("xrp", "Ripple", "xrp"),
        ("zano", "Zano", "zano"),
        ("zec", "Zcash", "zec"),
    ];
    let mut out: Vec<Asset> = TABLE
        .iter()
        .map(|(t, n, net)| Asset::new(t, n, net))
        .collect();
    out.sort_by(|a, b| a.ticker.cmp(&b.ticker).then(a.network.cmp(&b.network)));
    out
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
    /// Which rail produced this quote, so creating it goes back to the
    /// same service even if the selected rail has since changed.
    pub rail: Rail,
    /// Whether this quote is floating (market) or fixed (rate-locked).
    pub rate_mode: RateMode,
    /// The smallest order the pair accepts, from the quote. Creating
    /// below it is a guaranteed 400 whose body names no reason, so the
    /// client refuses first. Zero says the quote carried no minimum.
    pub min_from: f64,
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
    /// Held for review (GhostSwap `hold`): conditional, not terminal —
    /// the service may still complete or fail it, so polling continues.
    Held,
    /// The deposit window closed with no deposit (GhostSwap `overdue`).
    Overdue,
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
            "hold" | "verifying" => Self::Held,
            "overdue" => Self::Overdue,
            _ => Self::Unknown,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::New => "send the deposit",
            Self::Waiting => "waiting for deposit",
            Self::Confirming => "deposit confirming",
            Self::Sending => "provider sending",
            Self::Finished => "finished",
            Self::Failed => "failed — contact support",
            Self::Expired => "expired",
            Self::Halted => "halted — contact support",
            Self::Refunded => "refunded",
            Self::Held => "on hold — contact GhostSwap support",
            Self::Overdue => "overdue — no deposit in time",
        }
    }

    pub fn done(&self) -> bool {
        matches!(
            self,
            Self::Finished
                | Self::Failed
                | Self::Expired
                | Self::Halted
                | Self::Refunded
                | Self::Overdue
        )
    }

    /// The stable name written to the saved-order file. Never a label:
    /// labels are prose and can change; this is read back by `parse`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::New => "new",
            Self::Waiting => "waiting",
            Self::Confirming => "confirming",
            Self::Sending => "sending",
            Self::Finished => "finished",
            Self::Failed => "failed",
            Self::Expired => "expired",
            Self::Halted => "halted",
            Self::Refunded => "refunded",
            Self::Held => "hold",
            Self::Overdue => "overdue",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Trade {
    /// CypherGoat's id for the transaction (`CG-…`), which is what
    /// `/transaction` is looked up by.
    pub trade_id: String,
    /// Which rail created this trade; status refreshes go there.
    pub rail: Rail,
    /// Whether this trade was created with a floating or fixed rate.
    pub rate_mode: RateMode,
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

/// Maximum number of recent swap orders retained on disk.
pub const MAX_SAVED_ORDERS: usize = 20;

/// One recent swap kept on disk so it can be resumed after a restart.
///
/// Deliberately minimal: no deposit or payout address is stored. Those are
/// metadata about the wallet and can be asked of the service again by id
/// when the order is refreshed. The order id itself is still sensitive, so
/// the file is `0600`, capped at [`MAX_SAVED_ORDERS`], and removable
/// (`/set swap-save off`).
#[derive(Clone, Debug, PartialEq)]
pub struct SavedOrder {
    pub rail: Rail,
    pub rate_mode: RateMode,
    pub trade_id: String,
    pub status: TradeStatus,
    pub ticker_from: String,
    pub ticker_to: String,
    pub amount_from: f64,
    pub amount_to: f64,
    /// Unix seconds when the order was first saved (kept across updates).
    pub created_at: u64,
}

impl SavedOrder {
    pub fn from_trade(trade: &Trade, now: u64) -> Self {
        Self {
            rail: trade.rail,
            rate_mode: trade.rate_mode,
            trade_id: trade.trade_id.clone(),
            status: trade.status.clone(),
            ticker_from: trade.ticker_from.clone(),
            ticker_to: trade.ticker_to.clone(),
            amount_from: trade.amount_from,
            amount_to: trade.amount_to,
            created_at: now,
        }
    }

    /// The stub shown before the service answers a refresh: tickers,
    /// amounts, status and rail, with the addresses left empty.
    pub fn to_trade(&self) -> Trade {
        Trade {
            trade_id: self.trade_id.clone(),
            rail: self.rail,
            rate_mode: self.rate_mode,
            status: self.status.clone(),
            ticker_from: self.ticker_from.clone(),
            ticker_to: self.ticker_to.clone(),
            amount_from: self.amount_from,
            amount_to: self.amount_to,
            ..Trade::default()
        }
    }
}

fn swaps_path() -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xmrtui")
        .join("swaps")
}

fn swap_save_path() -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xmrtui")
        .join("swap-save")
}

/// Whether swap orders may be saved. On by default; `/set swap-save off`
/// writes `off` and removes the stored list.
pub fn swap_save_enabled() -> bool {
    let Ok(text) = std::fs::read_to_string(swap_save_path()) else {
        return true;
    };
    !text.trim().eq_ignore_ascii_case("off")
}

/// Turn saved orders on or off. Turning it off forgets what was stored:
/// a switch that keeps the old list would not be a privacy switch.
pub fn set_swap_save(on: bool) {
    let path = swap_save_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, if on { "on\n" } else { "off\n" });
    if !on {
        let _ = std::fs::remove_file(swaps_path());
    }
}

include!("swap_parts/01.rs");

include!("swap_parts/02.rs");

#[cfg(test)]
#[path = "swap_tests.rs"]
mod tests;
