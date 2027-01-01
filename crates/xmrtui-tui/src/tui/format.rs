use super::*;

/// Whether this binary can mix a seed passphrase into the spend key. Off
/// by default because it needs CryptoNight, i.e. a C compiler at build
/// time; a build without it must not pretend the field does anything.
pub(super) fn passphrase_supported() -> bool {
    cfg!(feature = "seed-passphrase")
}

/// Which single-line input is focused. `None` = the `/` prompt owns the
/// keyboard.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    // unlock
    UName,
    UPassword,
    UPassphrase,
    USeed,
    UHeight,
    UDaemon,
    // send pane
    SAddr,
    SAmount,
    SFrom,
    SPassword,
    // swap pane
    SwFrom,
    SwTo,
    SwAmount,
    SwPayout,
    // node pane
    NodeUrl,
    // add node card
    AddNodeUrl,
    AddNodeUser,
    AddNodePass,
    // new contact form
    ContactName,
    ContactAddr,
    // /password card
    PwCurrent,
    PwNew,
    PwConfirm,
    // /seed card
    SeedPassword,
    // /keys card
    KeysPassword,
    DeleteAccountPassword,
    WalletFilePassword,
    // /request card
    ReqAmount,
    // /donate card
    DonateAmount,
}

/// `/keys`: password gate shown before revealing private view/spend keys.
#[derive(Default)]
pub struct KeysAuth {
    pub password: Zeroizing<String>,
}

/// `/themes`: a modal list where moving the highlight re-skins the whole
/// app behind it. Only Enter keeps the palette, because a preview the
/// user walked past should not survive as their setting.
#[derive(Clone)]
pub struct KeysCard {
    pub address: String,
    pub view_hex: Zeroizing<String>,
    pub spend_hex: Option<Zeroizing<String>>,
}

#[derive(Clone, Debug)]
pub struct AccountRow {
    pub index: u32,
    pub label: Option<String>,
    pub balance: u64,
}

#[derive(Clone, Debug)]
pub struct AccountPicker {
    pub sel: usize,
    pub rows: Vec<AccountRow>,
}

#[derive(Clone, Copy)]
pub struct LangPicker {
    pub sel: usize,
    pub original: usize,
}

#[derive(Clone, Copy)]
pub struct ThemePicker {
    pub sel: usize,
    /// Palette in use when the picker opened; esc puts it back.
    pub(super) origin: usize,
}

#[derive(Clone, Copy)]
pub struct FeePicker {
    pub sel: usize,
    /// Priority in use when the picker opened; esc puts it back.
    pub(super) origin: usize,
}

#[derive(Clone, Copy)]
pub struct NetworkPicker {
    pub sel: usize,
    /// Network in use when the picker opened; esc puts it back.
    pub(super) origin: usize,
}

/// `/local` → `o`: the node's config file as an editable list.
///
/// The rows are read from disk when the card opens and rewritten one value
/// at a time, so the file stays the single source of truth for the node and
/// every option in it — not only the ones this screen knows by name — is
/// reachable.
pub struct NodeOpts {
    pub rows: Vec<local::Setting>,
    pub sel: usize,
    /// The value being typed, while a row is in edit mode.
    pub edit: Option<String>,
    /// Why the last edit was refused: text that is not a TOML value.
    pub error: Option<String>,
}

/// `/fiat` with no currency: the list to choose one from.
///
/// Unlike the theme picker, moving the highlight changes nothing. Every
/// row here would be a poll, and a rate-limited API does not answer fifty
/// requests because someone pressed the down arrow. Enter is the only key
/// that quotes anything.
#[derive(Clone)]
pub struct FiatPicker {
    pub sel: usize,
    /// The currency being quoted when the list opened, marked in the rows
    /// so the question a bare `/fiat` used to answer is still answered
    /// once the highlight has moved away from it.
    pub(super) current: Option<&'static str>,
    /// What has been typed to narrow the list. Fifty rows is a scroll and
    /// a guess; three letters is a row and Enter.
    pub(super) query: String,
    /// `s`: the same rows in a different order. False is the ordered list
    /// the section describes (dollar, pins, table); true is code A–Z.
    pub(super) alpha: bool,
}

/// The proxy behind the `.onion` rows, as the Node pane reports it.
///
/// Up or down is not the whole story: a Tor that answers on its SOCKS port
/// but has not finished bootstrapping will accept a connection and then
/// stall while it builds a circuit, which is exactly the first dial after
/// a start. The progress line is what tells those apart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TorState {
    /// `None` until the first probe has answered.
    pub up: Option<bool>,
    /// A start or stop is in flight, so the endpoint is about to change.
    pub starting: bool,
    /// The last `Bootstrapped NN%` line of the Tor this app started.
    pub bootstrap: Option<tor::Bootstrap>,
}

impl TorState {
    /// What the Node pane says about Tor, given the mode and endpoint.
    ///
    /// The order is by how much each answer explains: progress beats a
    /// start in flight, which beats a bare up/down, because the first
    /// dial is slow for a reason the number names.
    pub fn line(&self, mode: tor::Mode, socks: &str) -> String {
        let base = match mode {
            tor::Mode::Off => return "tor off — .onion nodes need /set tor on".to_string(),
            tor::Mode::On => format!("tor on · socks {socks}"),
            tor::Mode::Only => {
                format!("tor only · socks {socks} · clearnet daemons refused")
            }
        };
        if self.starting {
            return format!("{base} · starting tor…");
        }
        if self.up == Some(false) {
            return format!("{} — nothing listening on socks {socks}", tor::NOT_RUNNING);
        }
        // A bootstrap line belongs to a proxy that is answering: one from
        // a previous run must not claim progress for a dead one.
        if let Some(b) = self.bootstrap.as_ref().filter(|b| !b.done()) {
            return if b.phase.is_empty() {
                format!("{base} · bootstrapping {}%", b.percent)
            } else {
                format!("{base} · bootstrapping {}% ({})", b.percent, b.phase)
            };
        }
        if self.bootstrap.as_ref().is_some_and(|b| b.done()) {
            return format!("{base} · bootstrapped");
        }
        base
    }
}

/// One row's answer from the Node pane's `r` re-test.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeHealth {
    pub url: String,
    /// Time to the node's height. Zero when `error` explains why there is
    /// no answer.
    pub ms: u64,
    pub height: u64,
    pub error: String,
}

/// A host that fits its column. Onion names are 62 characters, so the
/// row would otherwise cut off the `.onion` suffix that says what it is;
/// keeping the start and the end leaves both the operator and the reason
/// for the `tor` mark readable.
pub(super) fn host_text(host: &str) -> String {
    const KEEP: usize = 40;
    let chars: Vec<char> = host.chars().collect();
    if chars.len() <= KEEP {
        return host.to_string();
    }
    let head: String = chars[..8].iter().collect();
    let tail: String = chars[chars.len() - 24..].iter().collect();
    format!("{head}…{tail}")
}

/// Split `s` into character chunks of at most `w` chars (UTF-8 safe, so
/// multi-byte characters like `'•'` are never sliced mid-codepoint).
pub(super) fn char_chunks(s: &str, w: usize) -> Vec<String> {
    let w = w.max(1);
    let chars: Vec<char> = s.chars().collect();
    chars.chunks(w).map(|c| c.iter().collect()).collect()
}

/// `842ms` / `1.8s` — a number that fits the probe column and reads at a
/// glance; nobody needs millisecond precision on a second-long dial.
pub(super) fn ms_text(ms: u64) -> String {
    if ms >= 1_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else {
        format!("{ms}ms")
    }
}

/// Which half of the pair an asset list is choosing for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwapSide {
    Sell,
    Buy,
}

/// A chain as a person reads it: the catalogue's ids are short slugs
/// (`poly`, `arb`, `bsc`) meant for requests, not for a screen. Unknown
/// ids fall back to the id itself, capitalised, so a chain added to the
/// catalogue tomorrow still shows as *something* rather than vanishing.
pub(crate) fn network_name(net: &str) -> String {
    let name = match net.trim().to_lowercase().as_str() {
        "ada" => "Cardano",
        "algo" => "Algorand",
        "arb" => "Arbitrum",
        "atom" => "Cosmos",
        "avax" => "Avalanche",
        "base" => "Base",
        "bch" => "Bitcoin Cash",
        "bnb" => "BNB Chain",
        "bsc" => "BNB Chain",
        "btc" => "Bitcoin",
        "dash" => "Dash",
        "dcr" => "Decred",
        "doge" => "Dogecoin",
        "dot" => "Polkadot",
        "etc" => "Ethereum Classic",
        "eth" => "Ethereum",
        "firo" => "Firo",
        "hbar" => "Hedera",
        "hive" => "Hive",
        "lightning" => "Lightning",
        "ltc" => "Litecoin",
        "matic" => "Polygon",
        "near" => "NEAR",
        "op" => "Optimism",
        "poly" => "Polygon",
        "sol" => "Solana",
        "sui" => "Sui",
        "ton" => "TON",
        "tron" => "Tron",
        "trx" => "Tron",
        "xmr" => "Monero",
        "xrp" => "XRP",
        "zec" => "Zcash",
        // A slug that is not a chain name already: `usdc` and `tusd`
        // are ids in their own right, and upper case reads as the
        // ticker they are rather than as a typo.
        other if other.chars().count() <= 5 => return other.to_uppercase(),
        other => return title_case(other),
    };
    name.to_string()
}

/// A coin's colour, as its own project wears it: bitcoin orange,
/// monero's red-orange, tether green. A pair reads as coins rather than
/// as two words, and the ticker stays findable at a glance in a list of
/// sixty.
///
/// These are not palette tokens — a coin keeps its brand in every theme
/// — but a light desk would swallow a saturated hue, so the same colour
/// is darkened when the card behind it is bright. Unknown tickers keep
/// the theme's text colour instead of inventing one.
pub(super) fn asset_color(ticker: &str) -> Option<Color> {
    let (r, g, b) = match ticker.trim().to_lowercase().as_str() {
        "aave" => (0xB6, 0x50, 0x9E),
        "ada" => (0x34, 0x68, 0xD1),
        "algo" => (0x00, 0xC4, 0xB3),
        "apt" => (0x4C, 0x9E, 0xEB),
        "arb" => (0x28, 0xA0, 0xF0),
        "arrr" => (0x22, 0xB5, 0x73),
        "atom" => (0x8E, 0x8F, 0xB5),
        "avax" => (0xE8, 0x41, 0x42),
        "ban" => (0xFB, 0xDD, 0x11),
        "base" => (0x4C, 0x7D, 0xFF),
        "bat" => (0xFF, 0x50, 0x00),
        "bch" => (0x8D, 0xC3, 0x51),
        "bnb" => (0xF0, 0xB9, 0x0B),
        "btc" => (0xF7, 0x93, 0x1A),
        "busd" => (0xF0, 0xB9, 0x0B),
        "dai" => (0xF5, 0xAC, 0x37),
        "dash" => (0x00, 0x8C, 0xE7),
        "dcr" => (0x2E, 0xD6, 0xA1),
        "doge" => (0xC2, 0xA6, 0x33),
        "dot" => (0xE6, 0x00, 0x7A),
        "etc" => (0x3A, 0xB8, 0x3A),
        "eth" => (0x8A, 0x92, 0xE8),
        "firo" => (0xD9, 0x4F, 0x8A),
        "fusd" => (0x6E, 0x56, 0xCF),
        "gusd" => (0x00, 0xA3, 0xC4),
        "hbar" => (0x4E, 0xA8, 0xDE),
        "hive" => (0xE3, 0x13, 0x37),
        "leo" => (0xF5, 0xA6, 0x23),
        "link" => (0x4F, 0x73, 0xE0),
        "ltc" => (0x9E, 0xA7, 0xB3),
        "near" => (0x00, 0xC0, 0x8B),
        "op" => (0xFF, 0x04, 0x20),
        "paxg" => (0xF0, 0xC1, 0x2A),
        "poly" => (0x82, 0x47, 0xE5),
        "shib" => (0xFF, 0xA4, 0x09),
        "sol" => (0x99, 0x45, 0xFF),
        "sui" => (0x6F, 0xBC, 0xF0),
        "tel" => (0x14, 0xC8, 0xFF),
        "trx" => (0xEF, 0x00, 0x27),
        "tusd" => (0x27, 0xB4, 0xA6),
        "usdc" => (0x27, 0x75, 0xCA),
        "usdt" => (0x26, 0xA1, 0x7B),
        "xmr" => (0xFF, 0x66, 0x00),
        "xrp" => (0x6F, 0xA8, 0xE8),
        "zec" => (0xF4, 0xB7, 0x28),
        _ => return None,
    };
    Some(theme_color(r, g, b))
}

/// A brand colour adapted to the current card: light themes darken it
/// and dark themes lighten it until it reaches 3:1 against the card, so
/// a saturated hue stays legible on paper or on black.
pub(super) fn theme_color(r: u8, g: u8, b: u8) -> Color {
    let rgb = match theme::palette().card {
        Color::Rgb(cr, cg, cb) => adapt_on((r, g, b), (cr, cg, cb)),
        _ => (r, g, b),
    };
    Color::Rgb(rgb.0, rgb.1, rgb.2)
}

pub(crate) fn adapt_on((r, g, b): (u8, u8, u8), card: (u8, u8, u8)) -> (u8, u8, u8) {
    let light = (card.0 as u16 + card.1 as u16 + card.2 as u16) / 3 > 140;
    let mix = |c: u8, toward: u8, steps: i32| {
        (c as i32 + (toward as i32 - c as i32) * steps / 10).clamp(0, 255) as u8
    };
    let mut c = if light {
        (mix(r, 0, 4), mix(g, 0, 4), mix(b, 0, 4))
    } else {
        (r, g, b)
    };
    if !light {
        for step in 1..=10 {
            if contrast(c, card) >= 3.0 {
                break;
            }
            c = (mix(r, 255, step), mix(g, 255, step), mix(b, 255, step));
        }
    }
    c
}

pub(super) fn luminance((r, g, b): (u8, u8, u8)) -> f64 {
    let lin = |c: u8| {
        let v = c as f64 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

pub(crate) fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// A fiat currency's colour, from the notes and flags that mark it in
/// the world: dollar green, euro blue, yen red, rupee saffron. Like coin
/// colours, these stay the same in every theme and are darkened on a
/// light card.
pub(crate) fn fiat_color(code: &str) -> Option<Color> {
    let (r, g, b) = fiat_rgb(code)?;
    Some(theme_color(r, g, b))
}

pub(crate) fn fiat_rgb(code: &str) -> Option<(u8, u8, u8)> {
    Some(match code.trim().to_lowercase().as_str() {
        "aed" => (0x00, 0x97, 0x39),
        "ars" => (0x4A, 0x9E, 0xDB),
        "aud" => (0x2F, 0x6F, 0xDB),
        "bdt" => (0x00, 0x6A, 0x4E),
        "bgn" => (0x00, 0x96, 0x6E),
        "brl" => (0x00, 0x9C, 0x3B),
        "cad" => (0xE0, 0x4B, 0x4B),
        "chf" => (0xD5, 0x2B, 0x1E),
        "clp" => (0x2B, 0x6C, 0xB0),
        "cny" => (0xDE, 0x29, 0x10),
        "cop" => (0xEA, 0xB3, 0x08),
        "czk" => (0x11, 0x45, 0x7E),
        "dkk" => (0xC6, 0x0C, 0x30),
        "egp" => (0xC9, 0xA2, 0x27),
        "eur" => (0x3B, 0x6F, 0xE0),
        "gbp" => (0x8B, 0x5C, 0xF6),
        "ghs" => (0x00, 0x6B, 0x3F),
        "hkd" => (0xC8, 0x10, 0x2E),
        "huf" => (0x47, 0x70, 0x50),
        "idr" => (0xDC, 0x26, 0x26),
        "ils" => (0x25, 0x63, 0xEB),
        "inr" => (0xF5, 0x9E, 0x0B),
        "isk" => (0x02, 0x52, 0x9C),
        "jpy" => (0xE5, 0x48, 0x4D),
        "kes" => (0xC8, 0x1E, 0x1E),
        "krw" => (0x2B, 0x62, 0xC9),
        "kwd" => (0x00, 0x7A, 0x3D),
        "lkr" => (0x8D, 0x15, 0x3A),
        "mxn" => (0x00, 0x68, 0x47),
        "myr" => (0xD6, 0x28, 0x28),
        "ngn" => (0x00, 0x87, 0x51),
        "nok" => (0xBA, 0x0C, 0x2F),
        "nzd" => (0x2E, 0x5A, 0xAC),
        "pen" => (0xD9, 0x10, 0x23),
        "php" => (0x1D, 0x4E, 0xD8),
        "pkr" => (0x2E, 0x8B, 0x57),
        "pln" => (0xDC, 0x14, 0x3C),
        "pyg" => (0xD5, 0x2B, 0x1E),
        "ron" => (0x2B, 0x5E, 0xA7),
        "rub" => (0x25, 0x63, 0xEB),
        "sar" => (0x00, 0x6C, 0x35),
        "sek" => (0x3B, 0x82, 0xF6),
        "sgd" => (0xEF, 0x33, 0x40),
        "thb" => (0xA5, 0x19, 0x31),
        "try" => (0xE3, 0x0A, 0x17),
        "twd" => (0x3B, 0x7D, 0xD8),
        "uah" => (0x25, 0x63, 0xEB),
        "usd" => (0x3D, 0xA3, 0x5D),
        "uyu" => (0x2B, 0x6C, 0xB0),
        "vnd" => (0xDA, 0x25, 0x1D),
        "zar" => (0x00, 0x77, 0x49),
        _ => return None,
    })
}

/// The flag that stands for a currency: the issuer's home for most,
/// the union's for the euro. Shown beside the code in the `/fiat` picker
/// where a glance beats reading three letters.
pub(crate) fn fiat_flag(code: &str) -> Option<&'static str> {
    match code.trim().to_lowercase().as_str() {
        "aed" => Some("🇦🇪"),
        "ars" => Some("🇦🇷"),
        "aud" => Some("🇦🇺"),
        "bdt" => Some("🇧🇩"),
        "bgn" => Some("🇧🇬"),
        "brl" => Some("🇧🇷"),
        "cad" => Some("🇨🇦"),
        "chf" => Some("🇨🇭"),
        "clp" => Some("🇨🇱"),
        "cny" => Some("🇨🇳"),
        "cop" => Some("🇨🇴"),
        "czk" => Some("🇨🇿"),
        "dkk" => Some("🇩🇰"),
        "egp" => Some("🇪🇬"),
        "eur" => Some("🇪🇺"),
        "gbp" => Some("🇬🇧"),
        "ghs" => Some("🇬🇭"),
        "hkd" => Some("🇭🇰"),
        "huf" => Some("🇭🇺"),
        "idr" => Some("🇮🇩"),
        "ils" => Some("🇮🇱"),
        "inr" => Some("🇮🇳"),
        "isk" => Some("🇮🇸"),
        "jpy" => Some("🇯🇵"),
        "kes" => Some("🇰🇪"),
        "krw" => Some("🇰🇷"),
        "kwd" => Some("🇰🇼"),
        "lkr" => Some("🇱🇰"),
        "mxn" => Some("🇲🇽"),
        "myr" => Some("🇲🇾"),
        "ngn" => Some("🇳🇬"),
        "nok" => Some("🇳🇴"),
        "nzd" => Some("🇳🇿"),
        "pen" => Some("🇵🇪"),
        "php" => Some("🇵🇭"),
        "pkr" => Some("🇵🇰"),
        "pln" => Some("🇵🇱"),
        "pyg" => Some("🇵🇾"),
        "ron" => Some("🇷🇴"),
        "rub" => Some("🇷🇺"),
        "sar" => Some("🇸🇦"),
        "sek" => Some("🇸🇪"),
        "sgd" => Some("🇸🇬"),
        "thb" => Some("🇹🇭"),
        "try" => Some("🇹🇷"),
        "twd" => Some("🇹🇼"),
        "uah" => Some("🇺🇦"),
        "usd" => Some("🇺🇸"),
        "uyu" => Some("🇺🇾"),
        "vnd" => Some("🇻🇳"),
        "zar" => Some("🇿🇦"),
        _ => None,
    }
}

/// A fiat symbol in its currency's colour, bold, like an asset ticker.
pub(super) fn fiat_style(code: &str) -> Style {
    let st = match fiat_color(code) {
        Some(c) => Style::default().fg(c),
        None => theme::text(),
    };
    st.add_modifier(Modifier::BOLD)
}

/// A ticker in its coin's colour, bold: the colour alone is decoration on
/// a monochrome theme, the weight is what makes it read.
pub(super) fn asset_style(ticker: &str) -> Style {
    let st = match asset_color(ticker) {
        Some(c) => Style::default().fg(c),
        None => theme::text(),
    };
    st.add_modifier(Modifier::BOLD)
}

/// First letter up, rest as it is: `wownero` becomes `Wownero`, and a
/// string that already starts upper-case is left alone.
pub(super) fn title_case(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// The swap form's asset list: every ticker on every chain it moves on.
///
/// A pair is two assets, and an asset is a ticker *and* a chain: `usdt`
/// on tron is not `usdt` on eth, and a list that showed only tickers
/// would be inviting the wrong kind of transfer. Typing narrows the
/// rows; Enter takes the highlighted one.
#[derive(Clone)]
pub struct AssetPicker {
    pub side: SwapSide,
    pub sel: usize,
    pub query: String,
}

/// What the receive-to list can answer: one of the wallet's own
/// addresses, or the next subaddress, which does not exist until asked
/// for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayoutChoice {
    Address(Option<u32>),
    New,
}

/// The swap form's receive-to list: main, every subaddress handed out,
/// and one row that hands out another. Picking that row is what makes a
/// new address reachable without leaving the pane or knowing a chord.
#[derive(Clone, Copy, Default)]
pub struct PayoutPicker {
    pub sel: usize,
}

/// `/contact`: the address book. A modal list with no search: a name is
/// what the list is for, and a wallet usually holds a handful. It is
/// opened by the command and by `^O` from the send and receive panes,
/// where an address is what the screen wants next.
#[derive(Clone, Copy, Default)]
pub struct ContactPicker {
    pub sel: usize,
}

/// The address book's `a`: a name and an address, saved on Enter.
/// Typed as text until the save, so a half-typed address never becomes
/// a contact. The list stays open behind it, so esc goes back to the
/// list rather than closing both.
#[derive(Default)]
pub struct ContactForm {
    pub name: String,
    pub addr: String,
}

/// The `/password` card: the current password, the new one, and the new
/// one again. Kept apart from the unlock buffers so a half-typed change
/// can never be submitted by the unlock form, and dropped whole when the
/// card closes.
#[derive(Default)]
pub struct PasswordChange {
    pub current: Zeroizing<String>,
    pub new: Zeroizing<String>,
    pub confirm: Zeroizing<String>,
}

/// The `/seed` card: the file password, then the 25 words.
///
/// The words are the wallet itself, so an unlocked session is not enough
/// to print them — someone who walked up to the terminal is exactly who
/// the file password is for.
#[derive(Default)]
pub struct SeedCard {
    pub password: Zeroizing<String>,
}

/// The `/account delete` confirmation card: asks for the file password
/// before hiding an account and clearing its labels.
pub struct DeleteAccountCard {
    pub account: u32,
    pub label: Option<String>,
    pub password: Zeroizing<String>,
}

/// What the file-password card will do once the password checks out.
#[derive(Clone)]
pub enum WalletFileAction {
    Delete,
    Rename { to: String },
}

/// The `/rm` and `/rename` confirmation card: asks for the file password
/// before deleting or renaming a wallet file, which is the only copy of
/// those keys on the machine.
pub struct WalletFileCard {
    pub name: String,
    pub action: WalletFileAction,
    pub password: Zeroizing<String>,
}

/// The `/request` card (and `a` on the receive pane): the amount to ask
/// for and the address to ask it to. Text until Enter, like every other
/// form here, so a half-typed number is never a request.
#[derive(Default)]
pub struct RequestCard {
    pub amount: String,
}

/// The `/donate` card: an amount to tip, the project's address, and the
/// QR the two make. Text until Enter, like every other form here — Enter
/// opens the normal send review, which is what actually signs and pays.
#[derive(Default)]
pub struct DonateCard {
    pub amount: String,
}

/// The Add node card (`a` in the Nodes pane): a host/URL and an optional
/// login. The password is zeroized on drop like every other secret buffer.
#[derive(Default)]
pub struct AddNode {
    pub url: String,
    pub user: String,
    pub password: Zeroizing<String>,
}

/// One editable line of the batch form. Kept as text until review, so a
/// half-typed address is not mistaken for one that parses.
#[derive(Default, Clone)]
pub struct SendRow {
    pub addr: String,
    pub amount: String,
}

pub struct SendConfirm {
    /// The rows as typed. A form edit after the quote must invalidate
    /// it, and comparing the parsed values would miss a change of
    /// spelling that pays the same place.
    pub request: Vec<(String, String)>,
    /// The same rows parsed: canonical address text and piconero.
    pub recipients: Vec<(String, u64)>,
    /// Everything the recipients get, fee excluded.
    pub total: u64,
    pub inputs_sum: u64,
    pub n_inputs: usize,
    /// Quoted from a real build, so it is the fee that gets paid — not
    /// `inputs − amount`, which is change and fee together.
    pub fee: u64,
    pub change: u64,
    /// The level the quote was built at. Kept here so a `/fee` typed
    /// between review and Enter cannot make the screen describe one
    /// transaction and the broadcast pay for another.
    pub priority: wallet::FeeLevel,
    /// This is a sweep: the amount was solved from the inputs, there is
    /// no change, and broadcasting it empties the wallet.
    pub sweep: bool,
    /// Set when the sweep is limited to the outputs of one transaction
    /// (`/sweep <address> tx <txid>`): the wallet is not emptied then.
    pub sweep_tx: Option<String>,
    /// `/sweep … below <xmr>` the quote was priced with, so a quote for a
    /// different bound is not mistaken for the form on screen.
    pub sweep_below: Option<u64>,
    /// How many outputs were picked on `/outputs` to fund this quote.
    /// Zero means automatic selection, which is what the review says.
    pub picked_inputs: usize,
    /// Which address funded the quote. Aggregate keeps the original
    /// wallet-wide selection; an Address restricts inputs and change to
    /// that subaddress (or the main address).
    pub source: wallet::SendSource,
}
