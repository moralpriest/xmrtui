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
pub const NOTE: &str = "Rates from CypherGoat, a non-custodial aggregator: it adds no fee of its own and holds no funds. The exchange named in the quote handles the swap.";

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
pub const GHOST_NOTE: &str = "Rates from GhostSwap, the direct counterparty: it holds the deposit during the swap, unlike the CypherGoat aggregator which holds nothing. The rate shown is already net of the network fee.";

/// Where StealthEX partner swaps are quoted and created.
pub const STEALTHEX_API_BASE: &str = "https://api.stealthex.io";

/// The environment variable holding the StealthEX partner API key.
pub const STEALTHEX_KEY_ENV: &str = "STEALTHEX_API_KEY";

/// What the swap screen says when StealthEX credentials are missing.
pub const NO_KEY_STEALTHEX: &str =
    "no StealthEX access — set STEALTHEX_API_KEY, or XMRTUI_RELAY for a relay";

/// What the caller is told about who takes a cut on the StealthEX rail.
/// Partner attribution rides on the API key itself, with no per-request
/// referral parameter to send.
pub const STEALTHEX_NOTE: &str = "Rates from StealthEX, the direct counterparty: it holds the deposit during the swap, unlike the CypherGoat aggregator which holds nothing.";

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
    /// StealthEX directly: one counterparty, holds the deposit mid-swap.
    StealthEx,
}

impl Rail {
    /// The machine name for output (`cyphergoat`/`ghostswap`/`stealthex`).
    pub fn name(&self) -> &'static str {
        match self {
            Self::CypherGoat => "cyphergoat",
            Self::GhostSwap => "ghostswap",
            Self::StealthEx => "stealthex",
        }
    }

    /// The display name for a screen line.
    pub fn label(&self) -> &'static str {
        match self {
            Self::CypherGoat => "CypherGoat",
            Self::GhostSwap => "GhostSwap",
            Self::StealthEx => "StealthEX",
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
        "ghostswap" | "ghost" => Ok(Rail::GhostSwap),
        "stealthex" | "stealth" => Ok(Rail::StealthEx),
        other => Err(format!(
            "unknown swap rail {other:?} — use cyphergoat, ghostswap, or stealthex"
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

/// The ticker StealthEX v2 expects. Like GhostSwap, StealthEX encodes the
/// chain into the symbol for multi-network stablecoins (`usdttrc20`,
/// `usdterc20`, `usdcsol`, etc.) rather than taking a separate network field.
pub fn stealthex_ticker(ticker: &str, network: &str) -> String {
    let t = ticker.trim().to_lowercase();
    let n = network.trim().to_lowercase();
    match t.as_str() {
        "usdt" => match n.as_str() {
            "tron" | "trx" | "trc20" => "usdttrc20".to_string(),
            "eth" | "erc20" | "ethereum" => "usdterc20".to_string(),
            "sol" | "solana" => "usdtsol".to_string(),
            "bsc" | "bep20" => "usdtbep20".to_string(),
            "matic" | "polygon" => "usdtmatic".to_string(),
            "arbitrum" | "arb" => "usdtarb".to_string(),
            "optimism" | "op" => "usdtop".to_string(),
            "ton" => "usdtton".to_string(),
            _ => "usdttrc20".to_string(),
        },
        "usdc" => match n.as_str() {
            "tron" | "trx" | "trc20" => "usdctrc20".to_string(),
            "sol" | "solana" => "usdcsol".to_string(),
            "base" => "usdcbase".to_string(),
            "arbitrum" | "arb" => "usdcarb".to_string(),
            "optimism" | "op" => "usdcop".to_string(),
            "matic" | "polygon" => "usdcmatic".to_string(),
            "eth" | "erc20" | "ethereum" | "" => "usdc".to_string(),
            _ => "usdc".to_string(),
        },
        _ => t,
    }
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
fn upsert_order(orders: &mut Vec<SavedOrder>, mut order: SavedOrder) {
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
    ) -> Result<Rate, String> {
        let params: Vec<(String, String)> = vec![
            ("coin1".into(), ticker_from.into()),
            ("coin2".into(), ticker_to.into()),
            ("network1".into(), network_from.into()),
            ("network2".into(), network_to.into()),
            ("amount".into(), amount_from.to_string()),
            ("best".into(), "false".into()),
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
        Ok(Rate {
            trade_id: str_field(&v["rates"], "EstimateId"),
            amount_from,
            amount_to: best.amount_to,
            provider: best.provider,
            quotes,
            min_from: num(&v["min"]),
            rail: Rail::CypherGoat,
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

/// A `StealthEX` partner client: one counterparty, quoted and created
/// directly via the v2 API (or through the swap relay), holding the
/// deposit while the swap runs.
///
/// In relay mode (`via_relay: true`), the relay holds `STEALTHEX_API_KEY`
/// and attaches `Authorization: Bearer ...` upstream so the client never
/// carries or exposes the key.
#[derive(Clone)]
pub struct StealthEx {
    /// Optional test-only client override; production instances resolve the
    /// HTTP client dynamically per request via [`swap_http_client`].
    client: Option<reqwest::Client>,
    /// The API base (or `{relay}/stealthex`), with no trailing slash.
    pub base: String,
    /// The partner API key (zeroized on drop; empty in relay mode).
    pub api_key: Zeroizing<String>,
    /// True when talking through the swap relay (no client key sent).
    via_relay: bool,
}

impl StealthEx {
    /// A direct client for the partner API with the given API key.
    #[must_use]
    pub fn new(api_key: String) -> Self {
        let api_key = Zeroizing::new(api_key);
        let trimmed = api_key.trim().to_string();
        Self::build(STEALTHEX_API_BASE.to_string(), trimmed, false)
    }

    /// A client pointed at a swap relay: the relay holds the API key, so
    /// this client sends no `Authorization` header.
    #[must_use]
    pub fn via_relay(base: String) -> Self {
        let base = format!("{}/stealthex", base.trim_end_matches('/'));
        Self::build(base, String::new(), true)
    }

    /// The client the environment asks for: [`RELAY_ENV`] (or
    /// [`RELAY_DEFAULT`]) when set, else direct with [`STEALTHEX_KEY_ENV`].
    #[must_use]
    pub fn from_env() -> Self {
        if let Some(base) = relay_choice(std::env::var(RELAY_ENV).ok().as_deref()) {
            return Self::via_relay(base);
        }
        let key = std::env::var(STEALTHEX_KEY_ENV).unwrap_or_default();
        Self::new(key)
    }

    fn build(base: String, api_key: String, via_relay: bool) -> Self {
        Self {
            client: None,
            base,
            api_key: Zeroizing::new(api_key),
            via_relay,
        }
    }

    fn http_client(&self) -> Result<reqwest::Client, String> {
        if let Some(client) = &self.client {
            return Ok(client.clone());
        }
        swap_http_client()
    }

    /// Whether a quote or a swap can be attempted.
    #[must_use]
    pub fn ready(&self) -> bool {
        self.via_relay || !self.api_key.is_empty()
    }

    /// Fail before a swap request when Tor is the route and its SOCKS port
    /// is not up, as in [`CypherGoat::preflight`].
    pub async fn preflight(&self) -> Result<(), String> {
        crate::tor::reachable().await
    }

    fn auth_header(&self) -> Option<Zeroizing<String>> {
        if self.via_relay || self.api_key.is_empty() {
            None
        } else {
            Some(Zeroizing::new(format!("Bearer {}", self.api_key.as_str())))
        }
    }

    async fn get(&self, path: &str) -> Result<Value, String> {
        let client = self.http_client().map_err(|e| format!("stealthex: {e}"))?;
        let url = format!("{}{}", self.base, path);
        let mut req = client.get(&url);
        if let Some(auth) = self.auth_header() {
            req = req.header("Authorization", auth.as_str());
        }
        let res = req
            .send()
            .await
            .map_err(|e| unreachable_label(e, &url, "stealthex"))?;
        stealthex_body(res).await
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value, String> {
        let client = self.http_client().map_err(|e| format!("stealthex: {e}"))?;
        let url = format!("{}{}", self.base, path);
        let mut req = client.post(&url).json(&body);
        if let Some(auth) = self.auth_header() {
            req = req.header("Authorization", auth.as_str());
        }
        let res = req
            .send()
            .await
            .map_err(|e| unreachable_label(e, &url, "stealthex"))?;
        stealthex_body(res).await
    }

    /// A floating-rate estimate, plus the pair's minimum deposit amount
    /// when the range endpoint answers.
    pub async fn quote(
        &self,
        ticker_from: &str,
        ticker_to: &str,
        network_from: &str,
        network_to: &str,
        amount_from: f64,
    ) -> Result<Rate, String> {
        let from = stealthex_ticker(ticker_from, network_from);
        let to = stealthex_ticker(ticker_to, network_to);
        let est_path = format!("/api/v2/estimate/{from}/{to}?amount={amount_from}");
        let range_path = format!("/api/v2/range/{from}/{to}");
        let (est_res, range_res) = tokio::join!(self.get(&est_path), self.get(&range_path));
        let min_from = range_res.ok().map(|r| num(&r["min_amount"])).unwrap_or(0.0);
        let v = est_res?;
        parse_stealthex_quote(&v, amount_from, min_from)
    }

    /// Create a floating-rate swap. Returns deposit details: send funds there.
    ///
    /// Never retried automatically: a swap created despite a lost answer
    /// must not be created a second time.
    pub async fn create(
        &self,
        ticker_from: &str,
        ticker_to: &str,
        network_from: &str,
        network_to: &str,
        amount_from: f64,
        address: &str,
    ) -> Result<Trade, String> {
        let from = stealthex_ticker(ticker_from, network_from);
        let to = stealthex_ticker(ticker_to, network_to);
        let body = serde_json::json!({
            "currency_from": from,
            "currency_to": to,
            "address_to": address,
            "amount_from": amount_from.to_string(),
            "fixed": false,
        });
        let v = self
            .post("/api/v2/exchange", body)
            .await
            .map_err(|e| format!("{e} — {from}→{to} {amount_from}"))?;
        let trade = parse_stealthex_trade(&v);
        if trade.deposit_addr.is_empty() {
            return Err("stealthex: swap created without a deposit address".to_string());
        }
        Ok(trade)
    }

    /// Track a swap by the id `StealthEX` gave it.
    pub async fn status(&self, id: &str) -> Result<Trade, String> {
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err("stealthex: invalid swap id".to_string());
        }
        let v = self.get(&format!("/api/v2/exchange/{id}")).await?;
        Ok(parse_stealthex_trade(&v))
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
    stealthex: StealthEx,
}

impl SwapRouter {
    /// Build a router from explicit rail clients (useful in tests).
    #[must_use]
    pub fn new(cyphergoat: CypherGoat, ghostswap: GhostSwap, stealthex: StealthEx) -> Self {
        Self {
            cyphergoat,
            ghostswap,
            stealthex,
        }
    }

    /// Build a router from the current process environment.
    #[must_use]
    pub fn from_env() -> Self {
        Self::new(
            CypherGoat::from_env(),
            GhostSwap::from_env(),
            StealthEx::from_env(),
        )
    }

    /// Whether `rail` has the credentials (or relay) needed to send requests.
    #[must_use]
    pub fn ready(&self, rail: Rail) -> bool {
        match rail {
            Rail::CypherGoat => self.cyphergoat.ready(),
            Rail::GhostSwap => self.ghostswap.ready(),
            Rail::StealthEx => self.stealthex.ready(),
        }
    }

    /// The missing-credentials message for `rail`.
    #[must_use]
    pub fn missing_key_message(rail: Rail) -> &'static str {
        match rail {
            Rail::CypherGoat => NO_KEY,
            Rail::GhostSwap => NO_KEY_GHOST,
            Rail::StealthEx => NO_KEY_STEALTHEX,
        }
    }

    /// The counterparty/commission disclaimer for `rail`.
    #[must_use]
    pub fn note(rail: Rail) -> &'static str {
        match rail {
            Rail::CypherGoat => NOTE,
            Rail::GhostSwap => GHOST_NOTE,
            Rail::StealthEx => STEALTHEX_NOTE,
        }
    }

    /// Fail fast with the rail's own missing-key message if `rail` is not ready.
    pub fn require_ready(&self, rail: Rail) -> Result<(), String> {
        if self.ready(rail) {
            Ok(())
        } else {
            Err(Self::missing_key_message(rail).to_string())
        }
    }

    /// Fail before a swap request when Tor is the route and its SOCKS port is down.
    pub async fn preflight(&self, rail: Rail) -> Result<(), String> {
        match rail {
            Rail::CypherGoat => self.cyphergoat.preflight().await,
            Rail::GhostSwap => self.ghostswap.preflight().await,
            Rail::StealthEx => self.stealthex.preflight().await,
        }
    }

    /// Request a quote on `rail` (running Tor preflight first).
    pub async fn quote(
        &self,
        rail: Rail,
        ticker_from: &str,
        ticker_to: &str,
        network_from: &str,
        network_to: &str,
        amount_from: f64,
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
                    )
                    .await
            }
            Rail::GhostSwap => {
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
            Rail::StealthEx => {
                self.stealthex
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
                    )
                    .await
            }
            Rail::GhostSwap => {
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
            Rail::StealthEx => {
                self.stealthex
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
            Rail::StealthEx => self.stealthex.status(id).await,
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

/// Read a StealthEX response: the error envelope names its reason, and
/// anything else is the HTTP status.
async fn stealthex_body(res: reqwest::Response) -> Result<Value, String> {
    let status = res.status();
    let body = crate::read_text_limited(res, crate::MAX_HTTP_BODY_JSON)
        .await
        .map_err(|e| format!("stealthex: {e}"))?;
    if !status.is_success() {
        return Err(stealthex_error(&body, status.as_u16()));
    }
    serde_json::from_str(&body).map_err(|e| format!("stealthex: json: {e}"))
}

/// StealthEX v2 errors are `{"err": {"kind": "...", "details": "..."}}`.
fn stealthex_error(body: &str, status: u16) -> String {
    let parsed = serde_json::from_str::<Value>(body).ok();
    let err = parsed.as_ref().and_then(|v| v.get("err"));
    let details = err
        .map(|e| crate::sanitize_error_snippet(&str_field(e, "details"), 200))
        .filter(|s| !s.is_empty())
        .or_else(|| {
            parsed
                .as_ref()
                .map(|v| crate::sanitize_error_snippet(&str_field(v, "message"), 200))
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_default();
    if details.is_empty() {
        return format!("stealthex: HTTP {status}");
    }
    let kind = err.map_or_else(String::new, |e| {
        crate::sanitize_error_snippet(&str_field(e, "kind"), 64)
    });
    if kind.is_empty() {
        format!("stealthex: {details}")
    } else {
        format!("stealthex: {details} ({kind})")
    }
}

/// A StealthEX estimate becomes a one-row [`Rate`].
fn parse_stealthex_quote(v: &Value, amount_from: f64, min_from: f64) -> Result<Rate, String> {
    let amount_to = num(&v["estimated_amount"]);
    if amount_to <= 0.0 {
        return Err("stealthex: quote without an amount".to_string());
    }
    Ok(Rate {
        trade_id: String::new(),
        amount_from,
        amount_to,
        provider: "StealthEX".to_string(),
        quotes: vec![Quote {
            provider: "StealthEX".to_string(),
            amount_to,
            kyc_level: 2,
        }],
        min_from,
        rail: Rail::StealthEx,
    })
}

/// Parse a StealthEX v2 exchange object (`POST /api/v2/exchange` or
/// `GET /api/v2/exchange/{id}`).
fn parse_stealthex_trade(v: &Value) -> Trade {
    let mut amount_from = num(&v["amount_from"]);
    if amount_from <= 0.0 {
        amount_from = num(&v["expected_amount"]);
    }
    Trade {
        trade_id: str_field(v, "id"),
        rail: Rail::StealthEx,
        status: TradeStatus::parse(&str_field(v, "status").to_lowercase()),
        deposit_addr: str_field(v, "address_from"),
        deposit_memo: str_field(v, "extra_id_from"),
        payout_addr: str_field(v, "address_to"),
        amount_from,
        amount_to: num(&v["amount_to"]),
        provider: "StealthEX".to_string(),
        ticker_from: str_field(v, "currency_from").to_lowercase(),
        ticker_to: str_field(v, "currency_to").to_lowercase(),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_order(id: &str, created_at: u64) -> SavedOrder {
        SavedOrder {
            rail: Rail::CypherGoat,
            trade_id: id.to_string(),
            status: TradeStatus::Waiting,
            ticker_from: "btc".to_string(),
            ticker_to: "xmr".to_string(),
            amount_from: 0.1,
            amount_to: 1.5,
            created_at,
        }
    }

    #[test]
    fn saved_orders_round_trip_without_addresses() {
        let orders = vec![sample_order("CG-1", 10), sample_order("CG-2", 20)];
        let text = render_orders(&orders);
        assert!(!text.contains("bc1"), "no address belongs in the file");
        let back = parse_orders(&text);
        assert_eq!(back.len(), 2);
        // Newest first.
        assert_eq!(back[0].trade_id, "CG-2");
        assert_eq!(back[1].trade_id, "CG-1");
        assert_eq!(back[0].ticker_from, "btc");
        assert_eq!(back[0].status, TradeStatus::Waiting);
    }

    #[test]
    fn upsert_updates_in_place_and_caps_the_list() {
        let mut orders: Vec<SavedOrder> = Vec::new();
        for i in 0..(MAX_SAVED_ORDERS + 5) {
            upsert_order(&mut orders, sample_order(&format!("CG-{i}"), i as u64));
        }
        assert_eq!(orders.len(), MAX_SAVED_ORDERS);
        assert_eq!(orders[0].trade_id, format!("CG-{}", MAX_SAVED_ORDERS + 4));

        let created = orders
            .iter()
            .find(|o| o.trade_id == "CG-10")
            .unwrap()
            .created_at;
        assert_eq!(created, 10);
        let mut same = sample_order("CG-10", 500);
        same.status = TradeStatus::Finished;
        upsert_order(&mut orders, same);
        let row = orders.iter().find(|o| o.trade_id == "CG-10").unwrap();
        assert_eq!(row.created_at, created, "update keeps the original time");
        assert_eq!(row.status, TradeStatus::Finished);
        assert_eq!(orders.iter().filter(|o| o.trade_id == "CG-10").count(), 1);
    }

    #[test]
    fn not_found_errors_are_recognised() {
        assert!(order_not_found("cyphergoat: Transaction not found"));
        assert!(order_not_found("ghostswap: swap not found (404)"));
        assert!(!order_not_found("cyphergoat: could not reach api"));
        assert!(!order_not_found(""));
    }

    #[test]
    fn bad_rows_are_skipped_not_trusted() {
        let text = "v1\t10\tcyphergoat\tCG-1\twaiting\tbtc\txmr\t0.1\t1.5\n\
                    garbage\n\
                    v1\t10\tsky\tCG-2\twaiting\tbtc\txmr\t0.1\t1.5\n";
        let back = parse_orders(text);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].trade_id, "CG-1");
    }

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

    /// The affiliate only earns when the code reaches CypherGoat, so the
    /// request itself is checked against a local listener: it is the one
    /// proof that needs no real trade to be placed.
    #[tokio::test]
    async fn a_created_swap_carries_the_affiliate_code() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut seen = String::new();
            let mut buf = [0u8; 1024];
            while !seen.contains("\r\n\r\n") {
                let n = sock.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            let body = r#"{"transaction":{"CGID":"CG-test","Address":"4addr","Status":"waiting"}}"#;
            let res = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(res.as_bytes()).await.unwrap();
            seen
        });

        // A direct client: the test must not depend on Tor being up.
        let cg = CypherGoat {
            client: Some({
                #[allow(deprecated)]
                let _ = rustls::crypto::ring::default_provider().install_default();
                reqwest::Client::new()
            }),
            base: format!("http://{addr}"),
            api_key: Zeroizing::new("test".to_string()),
            relay: false,
        };
        cg.create("", "xmr", "btc", "xmr", "btc", 1.0, "4addr", "fixedfloat")
            .await
            .unwrap();

        let request = server.await.unwrap();
        let line = request.lines().next().unwrap_or_default();
        assert!(line.starts_with("GET /swap?"), "{line}");
        assert!(line.contains("affiliate=CGE4907244"), "{line}");
        assert!(line.contains("source=xmrtui"), "{line}");
    }

    /// A refusal used to reach the pane as
    /// `cyphergoat: HTTP 400 {"error":{}}` — the body is an unnamed
    /// object, so the user learned nothing about which of the four
    /// numbers on the form was the problem. The order now rides along
    /// in the message, and the useless body does not.
    #[tokio::test]
    async fn a_refused_swap_names_the_order_it_sent() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            let body = r#"{"error":{}}"#;
            let res = format!(
                "HTTP/1.1 400 Bad Request\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(res.as_bytes()).await.unwrap();
        });

        let cg = CypherGoat {
            client: Some({
                #[allow(deprecated)]
                let _ = rustls::crypto::ring::default_provider().install_default();
                reqwest::Client::new()
            }),
            base: format!("http://{addr}"),
            api_key: Zeroizing::new("test".to_string()),
            relay: false,
        };
        let err = cg
            .create("", "xmr", "btc", "xmr", "btc", 0.0001, "4addr", "Bitania")
            .await
            .unwrap_err();
        assert_eq!(err, "cyphergoat: HTTP 400 — xmr→btc 0.0001 via Bitania");
        server.await.unwrap();
    }

    /// A dead host used to reach the pane as `http: error sending request
    /// for url (…?amount=0.11&…)`. The message names the host and route
    /// now, and keeps the query (amount, payout address) out of the log.
    #[tokio::test]
    async fn an_unreachable_host_says_which_route_failed() {
        // Bind then drop, so the port is almost certainly closed.
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let cg = CypherGoat {
            client: Some({
                #[allow(deprecated)]
                let _ = rustls::crypto::ring::default_provider().install_default();
                reqwest::Client::new()
            }),
            base: format!("http://{addr}"),
            api_key: Zeroizing::new("test".to_string()),
            relay: false,
        };
        let err = match cg.quote("eth", "xmr", "eth", "xmr", 0.11).await {
            Ok(r) => panic!(
                "nothing is listening, yet {} rates came back",
                r.quotes.len()
            ),
            Err(e) => e,
        };
        assert!(err.starts_with("cyphergoat: "), "{err}");
        assert!(!err.contains("http: "), "reqwest's own text leaked: {err}");
        assert!(!err.contains("amount"), "the query is not a message: {err}");
        assert!(err.contains(&addr.to_string()), "{err}");
    }

    /// A connection dropped without an answer is retried exactly once, so
    /// a quote survives a proxy restart instead of costing the user a key
    /// press. The second attempt is the one that answers here.
    #[tokio::test]
    async fn a_quote_retries_once_after_a_dropped_connection() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            // First attempt: accept and hang up, like a proxy that died.
            let (first, _) = listener.accept().await.unwrap();
            drop(first);
            // Second attempt: answer normally.
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            let res = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                ESTIMATE.len(),
                ESTIMATE
            );
            sock.write_all(res.as_bytes()).await.unwrap();
        });

        let cg = CypherGoat {
            client: Some({
                #[allow(deprecated)]
                let _ = rustls::crypto::ring::default_provider().install_default();
                reqwest::Client::new()
            }),
            base: format!("http://{addr}"),
            api_key: Zeroizing::new("test".to_string()),
            relay: false,
        };
        let rate = match cg.quote("eth", "xmr", "eth", "xmr", 0.11).await {
            Ok(r) => r,
            Err(e) => panic!("the retry did not happen: {e}"),
        };
        assert_eq!(rate.provider, "Bitania");
        assert_eq!(rate.min_from, 0.01886, "the pair minimum rides along");
        server.await.unwrap();
    }

    #[test]
    fn a_deposit_qr_names_the_chain_when_it_can() {
        // Native coins carry the amount in their own unit.
        assert_eq!(
            deposit_uri("btc", "bc1qexample", 0.00353161),
            "bitcoin:bc1qexample?amount=0.00353161"
        );
        assert_eq!(
            deposit_uri("xmr", "4addr", 0.5),
            "monero:4addr?tx_amount=0.5"
        );
        // Ethereum's URI counts wei, so the same half coin is not 0.5.
        assert_eq!(
            deposit_uri("eth", "0xabc", 0.5),
            "ethereum:0xabc?value=500000000000000000"
        );
        // A token has no safe transfer URI without its contract and
        // decimals: the address alone is the honest payload.
        assert_eq!(deposit_uri("usdt", "Taddr", 12.5), "Taddr");
        assert_eq!(deposit_uri("usdc", "0xabc", 1.0), "0xabc");
        assert_eq!(deposit_uri("btc", "  ", 1.0), "", "no address, no payload");
    }

    #[test]
    fn a_uri_amount_drops_trailing_zeros() {
        assert_eq!(uri_amount(0.5), "0.5");
        assert_eq!(uri_amount(1.0), "1");
        assert_eq!(uri_amount(0.00000001), "0.00000001");
        assert_eq!(uri_amount(-1.0), "0", "a payout is never negative");
        assert_eq!(uri_amount(f64::NAN), "0");
    }

    #[test]
    fn the_catalogue_collapses_duplicate_rows() {
        let json = r#"[
            {"ticker":"usdt","name":"Tether USD","network":"tron"},
            {"ticker":"usdt","name":"Tether USD","network":"eth"},
            {"ticker":"usdt","name":"Tether USD","network":"tron"},
            {"ticker":"","name":"nameless","network":"eth"},
            {"ticker":"doge","name":"Dogecoin"}
        ]"#;
        let assets = parse_assets(json);
        assert_eq!(assets.len(), 2, "one row per ticker and chain: {assets:?}");
        assert_eq!(assets[0].network, "eth");
        assert_eq!(assets[1].network, "tron");
        // A row with no chain cannot name one, so it is not offered.
        assert!(parse_assets("not json").is_empty());
    }

    #[test]
    fn a_search_finds_an_asset_by_ticker_name_or_chain() {
        let tether = Asset::new("usdt", "Tether USD", "tron");
        assert!(tether.matches("usdt"));
        assert!(tether.matches("tether"));
        assert!(tether.matches("tron"));
        assert!(tether.matches("  "));
        assert!(!tether.matches("sol"));
    }

    #[test]
    fn the_builtin_catalogue_keeps_every_chain_of_a_multi_chain_asset() {
        let assets = builtin_assets();
        assert!(SwapState::multi_net("usdt", &assets), "usdt is on several");
        assert!(!SwapState::multi_net("xmr", &assets), "xmr is on one");
        let tether = assets.iter().filter(|a| a.ticker == "usdt").count();
        assert!(
            tether >= 7,
            "tron, eth, bsc, sol, poly, arb, algo: {tether}"
        );
    }

    #[test]
    fn a_side_falls_back_to_the_tickers_usual_chain() {
        let s = SwapState {
            to: "usdt".to_string(),
            ..Default::default()
        };
        let assets = builtin_assets();
        assert_eq!(
            s.net_of(false, &assets),
            "tron",
            "nothing picked: the classic chain"
        );
        let s = SwapState {
            to: "usdt".to_string(),
            to_net: "eth".to_string(),
            ..Default::default()
        };
        assert_eq!(s.net_of(false, &assets), "eth", "a picked chain wins");
        // A ticker edited after the chain was picked cannot keep it.
        let s = SwapState {
            to: "doge".to_string(),
            to_net: "eth".to_string(),
            ..Default::default()
        };
        assert_eq!(s.net_of(false, &assets), "doge", "doge is not on eth");
    }

    /// The choice is made from the environment, with `direct` able to
    /// override whatever a build compiled in: unset and blank fall back to
    /// [`builtin_relay`], and `direct` turns even that off.
    #[test]
    fn a_relay_is_chosen_by_the_environment_or_the_build() {
        assert_eq!(relay_choice(None), builtin_relay());
        assert_eq!(relay_choice(Some("  ")), builtin_relay(), "blank is unset");
        assert_eq!(
            relay_choice(Some(" https://swap.example.org/ ")),
            Some("https://swap.example.org".to_string()),
            "the trailing slash would double up the route"
        );
        assert_eq!(relay_choice(Some("direct")), None);
        assert_eq!(
            relay_choice(Some("OFF")),
            None,
            "an escape hatch is not case-sensitive"
        );
        assert_eq!(relay_choice(Some("none")), None);
        if RELAY_DEFAULT.trim().is_empty() {
            assert_eq!(builtin_relay(), None, "a checkout talks to the API");
        }
    }

    #[test]
    fn a_relay_client_holds_no_key_and_needs_none() {
        let relay = CypherGoat::via_relay("https://swap.example.org/".to_string());
        assert!(relay.relay);
        assert!(relay.ready(), "a relay needs nothing from this machine");
        assert!(relay.api_key.is_empty());
        assert_eq!(relay.base, "https://swap.example.org");

        let direct = CypherGoat::new(" k ".to_string());
        assert!(!direct.relay);
        assert!(direct.ready());
        assert_eq!(direct.api_key.as_str(), "k");
        assert_eq!(direct.base, API_BASE);
        assert!(!CypherGoat::new(String::new()).ready(), "no key, no swaps");
    }

    #[test]
    fn wei_uses_exact_decimal_scaling_without_float_drift() {
        assert_eq!(wei(0.5), "500000000000000000");
        assert_eq!(wei(0.3), "300000000000000000");
        assert_eq!(wei(1.15), "1150000000000000000");
        assert_eq!(wei(0.000000000000000001), "1");
        assert_eq!(wei(0.0), "0");
        assert_eq!(wei(-1.0), "0");
        assert_eq!(wei(f64::NAN), "0");
    }

    #[test]
    fn cyphergoat_body_error_prefers_message_over_error() {
        // Previously `.max()` compared strings lexicographically, so "bad" beat "amount too low".
        let v: Value =
            serde_json::from_str(r#"{"error":"bad","message":"amount too low"}"#).unwrap();
        assert_eq!(cyphergoat_body_error(&v).as_deref(), Some("amount too low"));

        let v: Value = serde_json::from_str(r#"{"error":"bad pair"}"#).unwrap();
        assert_eq!(cyphergoat_body_error(&v).as_deref(), Some("bad pair"));

        let v: Value = serde_json::from_str(r#"{"error":{}}"#).unwrap();
        assert_eq!(cyphergoat_body_error(&v).as_deref(), Some("swap refused"));

        let v: Value = serde_json::from_str(r#"{"error":null}"#).unwrap();
        assert_eq!(cyphergoat_body_error(&v), None);
    }

    #[test]
    fn swap_http_client_caches_by_proxy_and_fails_closed() {
        assert!(swap_http_client_for(None).is_ok());
        assert!(swap_http_client_for(Some("socks5h://127.0.0.1:9050".to_string())).is_ok());
        let err = swap_http_client_for(Some("://bad proxy\n".to_string())).unwrap_err();
        assert!(err.contains("tor proxy"), "{err}");
    }

    #[test]
    fn write_orders_creates_0600_atomically() {
        let dir = std::env::temp_dir().join(format!("xmrtui-swaps-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("swaps");
        write_orders(&path, &[sample_order("CG-99", 42)]).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let back = parse_orders(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].trade_id, "CG-99");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn raw_http_error_body_is_truncated_and_stripped_of_controls() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            let body = format!("\x1b[31m<html>\n{}\n</html>", "A".repeat(400));
            let res = format!(
                "HTTP/1.1 502 Bad Gateway\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(res.as_bytes()).await.unwrap();
        });

        let cg = CypherGoat {
            client: Some(crate::tor::client_builder().build().unwrap()),
            base: format!("http://{addr}"),
            api_key: Zeroizing::new("test".to_string()),
            relay: false,
        };
        let err = cg.status("CG-1").await.unwrap_err();
        assert!(!err.contains('\x1b'), "ANSI escape leaked: {err:?}");
        assert!(!err.contains('\n'), "newline leaked: {err:?}");
        assert!(err.len() < 260, "unbounded error body: {}", err.len());
        server.await.unwrap();
    }

    #[test]
    fn catalogue_uses_cyphergoat_onion_whenever_tor_is_on() {
        assert_eq!(coins_url(crate::tor::Mode::Off), COINS_URL);
        assert_eq!(coins_url(crate::tor::Mode::On), COINS_URL_ONION);
        assert_eq!(coins_url(crate::tor::Mode::Only), COINS_URL_ONION);
        assert!(
            crate::tor::is_onion(COINS_URL_ONION),
            "onion catalogue must be a .onion host: {COINS_URL_ONION}"
        );
        assert!(COINS_URL_ONION.starts_with("http://"));
        assert!(COINS_URL_ONION.ends_with("/static/coins.json"));
    }

    #[tokio::test]
    #[ignore = "needs a live Tor SOCKS proxy"]
    async fn live_cyphergoat_onion_catalogue() {
        let proxy = reqwest::Proxy::all(format!("socks5h://{}", crate::tor::socks_addr()))
            .expect("tor socks proxy");
        let client = crate::tor::client_builder()
            .timeout(Duration::from_secs(20))
            .proxy(proxy)
            .build()
            .expect("tor http client");
        let cg = CypherGoat {
            client: Some(client),
            base: API_BASE.to_string(),
            api_key: Zeroizing::new(String::new()),
            relay: false,
        };
        let assets = cg
            .assets_from(COINS_URL_ONION)
            .await
            .expect("onion coins.json");
        assert!(
            assets
                .iter()
                .any(|a| a.ticker == "xmr" && a.network == "xmr"),
            "expected xmr in {} assets",
            assets.len()
        );
    }

    /// Through a relay the request carries no credential and no referral:
    /// the relay owns both and sets the affiliate on its side.
    #[tokio::test]
    async fn a_relay_request_carries_neither_the_key_nor_the_affiliate() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut seen = String::new();
            let mut buf = [0u8; 1024];
            while !seen.contains("\r\n\r\n") {
                let n = sock.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            let body = r#"{"transaction":{"CGID":"CG-test","Address":"4addr","Status":"waiting"}}"#;
            let res = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(res.as_bytes()).await.unwrap();
            seen
        });

        let cg = CypherGoat {
            client: Some({
                #[allow(deprecated)]
                let _ = rustls::crypto::ring::default_provider().install_default();
                reqwest::Client::new()
            }),
            base: format!("http://{addr}"),
            api_key: Zeroizing::new(String::new()),
            relay: true,
        };
        cg.create("", "xmr", "btc", "xmr", "btc", 1.0, "4addr", "fixedfloat")
            .await
            .unwrap();

        let request = server.await.unwrap();
        assert!(request
            .lines()
            .next()
            .unwrap_or_default()
            .starts_with("GET /swap?"));
        let lower = request.to_lowercase();
        assert!(
            !lower.contains("authorization"),
            "the relay's key is its own: {request}"
        );
        assert!(!lower.contains("affiliate="), "{request}");
        assert!(!lower.contains("source="), "{request}");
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

    #[test]
    fn a_ghost_quote_shows_the_net_received_amount() {
        // The shape the public endpoint really returns: the gross
        // amountTo is never what the user receives.
        let v: Value = serde_json::from_str(
            r#"{"quote":{"from":"xmr","to":"btc","amountFrom":"0.1","amountTo":"0.00069682","networkFee":"0.00001007","amountUserReceives":"0.00068675","min":"0.09185156"}}"#,
        )
        .expect("json");
        let r = parse_ghost_quote(&v, 0.1).expect("quote");
        assert_eq!(r.amount_to, 0.00068675, "net of the network fee, not gross");
        assert_eq!(r.amount_from, 0.1);
        assert_eq!(r.min_from, 0.09185156);
        assert_eq!(r.provider, "GhostSwap");
        assert_eq!(r.rail, Rail::GhostSwap);
        assert_eq!(r.quotes.len(), 1, "one counterparty, one row");
        assert_eq!(r.quotes[0].kyc_label(), "may ask", "no level is promised");
        assert!(r.trade_id.is_empty(), "float quotes carry no estimate id");
    }

    #[test]
    fn a_ghost_swap_parses_to_a_deposit_instruction() {
        let v: Value = serde_json::from_str(
            r#"{"swap":{"id":"gs-1","status":"waiting","from":"xmr","to":"btc","amountFrom":"0.1","amountExpectedTo":"0.00069682","networkFee":"0.00001007","payinAddress":"bc1qdep","payoutAddress":"4payout"}}"#,
        )
        .expect("json");
        let t = parse_ghost_trade(&v);
        assert_eq!(t.trade_id, "gs-1");
        assert_eq!(t.deposit_addr, "bc1qdep");
        assert_eq!(t.payout_addr, "4payout");
        assert_eq!(t.provider, "GhostSwap");
        assert_eq!(t.rail, Rail::GhostSwap);
        assert_eq!(t.status, TradeStatus::Waiting);
        assert!(
            (t.amount_to - 0.00068675).abs() < 1e-9,
            "expected payout minus network fee, got {}",
            t.amount_to
        );
        // A bare swap object parses too, id falling back to the
        // deprecated provider id.
        let bare: Value = serde_json::from_str(
            r#"{"providerSwapId":"gs-2","status":"hold","from":"xmr","to":"btc","payinAddress":"bc1qdep"}"#,
        )
        .expect("json");
        let t2 = parse_ghost_trade(&bare);
        assert_eq!(t2.trade_id, "gs-2");
        assert_eq!(t2.status, TradeStatus::Held);
        assert!(!t2.status.done(), "hold is conditional, polling continues");
    }

    #[test]
    fn ghost_status_words_map_to_the_shared_vocabulary() {
        assert_eq!(TradeStatus::parse("exchanging"), TradeStatus::Sending);
        assert_eq!(TradeStatus::parse("hold"), TradeStatus::Held);
        assert!(!TradeStatus::Held.done());
        assert_eq!(TradeStatus::parse("overdue"), TradeStatus::Overdue);
        assert!(
            TradeStatus::Overdue.done(),
            "no deposit in time is terminal"
        );
        assert!(TradeStatus::Overdue.label().contains("overdue"));
    }

    #[test]
    fn ghost_tickers_encode_only_the_documented_network() {
        assert_eq!(ghost_ticker("usdt", "tron"), "usdtrx");
        assert_eq!(ghost_ticker("USDT", "TRON"), "usdtrx");
        assert_eq!(ghost_ticker("usdt", "eth"), "usdt");
        assert_eq!(ghost_ticker(" XMR ", "xmr"), "xmr");
    }

    #[test]
    fn rail_names_parse_with_the_aggregator_as_default() {
        assert_eq!(parse_rail(None).unwrap(), Rail::CypherGoat);
        assert_eq!(parse_rail(Some("")).unwrap(), Rail::CypherGoat);
        assert_eq!(parse_rail(Some("cyphergoat")).unwrap(), Rail::CypherGoat);
        assert_eq!(parse_rail(Some(" GhostSwap ")).unwrap(), Rail::GhostSwap);
        assert_eq!(parse_rail(Some("ghost")).unwrap(), Rail::GhostSwap);
        let e = parse_rail(Some("bogus")).unwrap_err();
        assert!(e.contains("bogus"), "the bad value is named: {e}");
        assert_eq!(Rail::GhostSwap.name(), "ghostswap");
        assert_eq!(Rail::CypherGoat.label(), "CypherGoat");
    }

    #[test]
    fn a_ghost_error_envelope_surfaces_its_message() {
        let body = r#"{"error":{"type":"validation_error","code":"pair_unsupported","message":"Pair not supported"}}"#;
        assert_eq!(
            ghost_error(body, 400),
            "ghostswap: Pair not supported (pair_unsupported)"
        );
        assert_eq!(ghost_error("not json", 503), "ghostswap: HTTP 503");
        assert_eq!(
            ghost_error(r#"{"error":{"message":"boom"}}"#, 500),
            "ghostswap: boom",
            "a codeless envelope still says its message"
        );
    }

    #[test]
    fn idempotency_keys_are_uuid_v4_shaped_and_fresh() {
        let a = idempotency_key();
        let b = idempotency_key();
        assert_ne!(a, b, "each create attempt is its own order");
        assert_eq!(a.len(), 36);
        let lens: Vec<usize> = a.split('-').map(str::len).collect();
        assert_eq!(lens, [8, 4, 4, 4, 12], "hyphen shape: {a}");
        assert_eq!(&a[14..15], "4", "version nibble: {a}");
        assert!(
            ["8", "9", "a", "b"].contains(&&a[19..20]),
            "variant nibble: {a}"
        );
    }

    /// The create request itself is checked against a local listener:
    /// the colon-joined bearer credential, the idempotency key and the
    /// payout in the body are the parts a real trade would depend on.
    #[tokio::test]
    async fn a_ghost_create_sends_its_credentials_and_idempotency_key() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut seen = String::new();
            let mut buf = [0u8; 1024];
            // Read the headers, then the body they announce.
            while !seen.contains("\r\n\r\n") {
                let n = sock.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            let want = seen
                .lines()
                .find_map(|l| {
                    l.to_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                })
                .unwrap_or(0);
            while seen
                .len()
                .saturating_sub(seen.find("\r\n\r\n").unwrap_or(0) + 4)
                < want
            {
                let n = sock.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            let body = r#"{"swap":{"id":"gs-1","status":"waiting","from":"xmr","to":"btc","amountFrom":"0.1","amountExpectedTo":"0.00069682","networkFee":"0.00001007","payinAddress":"bc1qdep","payoutAddress":"4payout"}}"#;
            let res = format!(
                "HTTP/1.1 201 Created\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(res.as_bytes()).await.unwrap();
            seen
        });

        let ghost = GhostSwap {
            client: Some({
                #[allow(deprecated)]
                let _ = rustls::crypto::ring::default_provider().install_default();
                reqwest::Client::new()
            }),
            base: format!("http://{addr}"),
            public_key: "pk".to_string(),
            secret: Zeroizing::new("sk".to_string()),
        };
        let trade = ghost
            .create("xmr", "btc", "xmr", "btc", 0.1, "4payout")
            .await
            .expect("create against the listener");
        assert_eq!(trade.deposit_addr, "bc1qdep");
        assert_eq!(trade.rail, Rail::GhostSwap);

        let request = server.await.unwrap();
        let line = request.lines().next().unwrap_or_default();
        assert!(line.starts_with("POST /v1/swaps"), "{line}");
        let lower = request.to_lowercase();
        assert!(
            lower.contains("authorization: bearer pk:sk"),
            "the credential pair rides as one bearer token: {request}"
        );
        let key_line = request
            .lines()
            .find(|l| l.to_lowercase().starts_with("idempotency-key:"))
            .expect("an idempotency key header");
        let key = key_line.split(':').nth(1).unwrap_or("").trim();
        assert_eq!(key.len(), 36, "uuid v4 shape: {key}");
        assert_eq!(&key[14..15], "4", "version nibble: {key}");
        assert!(request.contains("\"address\":\"4payout\""), "{request}");
        assert!(request.contains("\"amountFrom\":\"0.1\""), "{request}");
        assert!(!request.contains("extraId"), "{request}");
    }

    #[test]
    fn stealthex_parsing_and_tickers() {
        assert_eq!(parse_rail(Some("stealthex")).unwrap(), Rail::StealthEx);
        assert_eq!(parse_rail(Some("stealth")).unwrap(), Rail::StealthEx);
        assert_eq!(Rail::StealthEx.name(), "stealthex");
        assert_eq!(Rail::StealthEx.label(), "StealthEX");

        assert_eq!(stealthex_ticker("usdt", "tron"), "usdttrc20");
        assert_eq!(stealthex_ticker("usdt", "eth"), "usdterc20");
        assert_eq!(stealthex_ticker("usdc", "sol"), "usdcsol");
        assert_eq!(stealthex_ticker("btc", "btc"), "btc");

        let q = serde_json::json!({ "estimated_amount": "12.077581" });
        let r = parse_stealthex_quote(&q, 0.1, 0.00024).unwrap();
        assert_eq!(r.provider, "StealthEX");
        assert_eq!(r.rail, Rail::StealthEx);
        assert!((r.amount_to - 12.077581).abs() < 1e-6);
        assert!((r.min_from - 0.00024).abs() < 1e-6);

        let tx = serde_json::json!({
            "id": "sx-123",
            "status": "verifying",
            "currency_from": "btc",
            "currency_to": "xmr",
            "amount_from": "0.1",
            "amount_to": "12.07",
            "address_from": "bc1qdep",
            "extra_id_from": "memo1",
            "address_to": "4payout"
        });
        let t = parse_stealthex_trade(&tx);
        assert_eq!(t.trade_id, "sx-123");
        assert_eq!(t.rail, Rail::StealthEx);
        assert_eq!(t.status, TradeStatus::Held);
        assert_eq!(t.deposit_addr, "bc1qdep");
        assert_eq!(t.deposit_memo, "memo1");
        assert_eq!(t.payout_addr, "4payout");

        assert_eq!(
            stealthex_error(
                r#"{"err":{"kind":"InvalidAmount","details":"Amount is out of range"}}"#,
                400
            ),
            "stealthex: Amount is out of range (InvalidAmount)"
        );
        assert!(order_not_found(
            "stealthex: Could not find exchange (NoExchange)"
        ));
    }
}
