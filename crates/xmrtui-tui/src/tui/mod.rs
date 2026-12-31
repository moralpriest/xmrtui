//! Terminal UI: a fixed chrome (title / body / footer) with one pane at
//! a time. No modals — every surface keeps a stable address on screen.
//!
//! The design rules live in `crate::theme`. What matters here:
//!   * every pane is a rounded card: one outline, one title in the top
//!     border, one fill. The dashboard is a hero balance card over an
//!     address card and an activity card
//!   * the real terminal cursor is placed in the focused field, so there
//!     is no fake `▌` span anywhere
//!   * values are clipped to their column instead of spilling over it

use std::{
    borrow::Cow,
    cell::RefCell,
    fmt::Write as _,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use ratatui::{
    layout::{Alignment, Constraint, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    symbols,
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Cell, Clear, LineGauge, Padding, Paragraph, Row, Scrollbar,
        ScrollbarOrientation, ScrollbarState, Sparkline, Table, TableState, Tabs,
    },
    Frame,
};

use crate::{
    cmd,
    daemon::{ConnStatus, DaemonState},
    theme::{self, Severity},
};
use xmrtui_core::{
    contacts, local, nodes, price,
    swap::{self, SwapState},
    tor,
    wallet::{self, format_xmr_short, AddressBalance, ScanPhase},
};
use zeroize::Zeroizing;

mod pickers;

/// Render a slim right-edge Ratatui scrollbar when `total` rows exceed the
/// visible viewport height, safely skipping empty/collapsed areas.
pub(super) fn render_scrollbar(f: &mut Frame, area: Rect, total: usize, pos: usize) {
    if area.width == 0 || area.height == 0 || total <= area.height.saturating_sub(1) as usize {
        return;
    }
    let mut sb_state = ScrollbarState::new(total).position(pos);
    let sb = Scrollbar::new(ScrollbarOrientation::VerticalRight)
        .begin_symbol(None)
        .end_symbol(None)
        .track_symbol(Some("│"))
        .thumb_symbol("┃")
        .track_style(theme::rule())
        .thumb_style(theme::accent_soft());
    f.render_stateful_widget(sb, area, &mut sb_state);
}

const STATUS_SECS: u64 = 6;

/// How an incoming payment announces itself: 1.6s of blinking, then a
/// steady line, gone after six. Long enough to catch from another window,
/// short enough that a wallet left open is not a light show.
const PAID_BLINK: Duration = Duration::from_millis(160);
const PAID_BLINK_UNTIL: Duration = Duration::from_millis(1600);
const PAID_SHOW: Duration = Duration::from_millis(6000);
const MENU_MAX: usize = 8;
/// Seconds of averaging for the scan-speed estimate: long enough to ride
/// out one slow batch, short enough that a real slowdown shows up.
const RATE_TAU: f64 = 12.0;
/// Below this the estimate is noise, and an ETA from noise is worse than
/// no ETA: "1.2 blk/s" over a chain reads as days and is never right.
const RATE_FLOOR: f64 = 0.05;
/// Braille spinner frame time. The 100ms draw loop advances it free.
const SPIN_MS: u128 = 110;

/// The project's donation address, shown by `/donate` with its QR so a
/// supporter can scan or copy it instead of typing 95 characters. Mainnet
/// only: a tip sent on a test network pays nobody.
/// Curated Monero Stratum pools (`(label, host:port)`). `None` = solo daemon.
pub const POPULAR_POOLS: &[(&str, &str)] = &[
    ("P2Pool (local)", "127.0.0.1:3333"),
    ("MoneroOcean", "gulf.moneroocean.stream:10128"),
    ("SupportXMR", "pool.supportxmr.com:3333"),
    ("HashVault", "pool.hashvault.pro:443"),
    ("HeroMiners", "monero.herominers.com:1111"),
];

pub const DONATE_ADDRESS: &str = "869qCzHTLkJEX4Q9B1KK8sdFroX1FQt1hWgojzVjSsAwDFrESZox3DeCGDNwcQTtR74jwawfAkKYh3WzHLPXT8C93XCtos6";
pub const DONATE_ALIAS: &str = "donate@xmrtui.com";

/// How old a tip may be and still be treated as the chain head. Two
/// minutes is Monero's block time: past that the head has probably moved,
/// and any "synced" claim is about a height nobody has confirmed.
const TIP_FRESH: Duration = Duration::from_secs(120);
/// Rows a page-up/down moves a selection.
const PAGE: i32 = 8;
/// How long the wallet may sit untouched before its keys are dropped.
/// Five minutes is long enough to read a transaction and short enough
/// that walking away from the terminal is not an unlocked wallet.
pub const LOCK_AFTER: Duration = Duration::from_secs(300);
/// How often the open `/local` pane asks systemd about the unit. Each ask
/// is two `systemctl` processes; a redraw is not the right clock for it.
pub const SERVICE_REFRESH: Duration = Duration::from_secs(3);

/// Whether a wallet that last saw input at `last` should lock at `now`.
/// A zero limit is off, which is why this is not a bare comparison:
/// `0 >= 0` would lock on the frame after any input.
pub fn lock_due(last: Instant, now: Instant, limit: Duration) -> bool {
    !limit.is_zero() && now.saturating_duration_since(last) >= limit
}

/// Where a value starts inside a form row, shared by every field and
/// every key/value pair so the form has one left edge.
const VALUE_X: u16 = theme::GUTTER + 2 + theme::LABEL_W + 1;

/// What stealth mode prints in place of a number or an address. Bullets
/// on purpose: a mask that kept the digits' width — or worse, their
/// digits — would leak how much is there, which is the one thing being
/// hidden.
pub const HIDDEN: &str = "••••";

/// Official circled-M, block-art fallback when no graphics protocol
/// (ssh, tmux without passthrough, tiny terminals).
const ASCII_LOGO: &[&str] = &[
    "     ▄▄▄▄▄▄▄     ",
    "   ▄▀       ▀▄   ",
    "  █  █     █  █  ",
    "  █  ██   ██  █  ",
    "  █  █ █ █ █  █  ",
    "  █  █  █  █  █  ",
    "   ▀▄       ▄▀   ",
    "     ▀▀▀▀▀▀▀     ",
];

/// Dashboard mark. Halfblocks are encoded once at this size.
pub const LOGO_W: u16 = 40;
pub const LOGO_H: u16 = 18;
/// Side mark on the create/open form.
pub const LOGO_SM_W: u16 = 22;
pub const LOGO_SM_H: u16 = 10;

/// A picture as unicode halfblocks: each cell is `▀` with the top pixel
/// as foreground and the bottom pixel as background, so it draws on any
/// terminal without a graphics protocol.
#[derive(Clone, Debug)]
pub struct Halfblocks {
    pub width: u16,
    pub height: u16,
    /// Row-major `width * height` cells: `(top_rgb, bottom_rgb)`.
    pub cells: Vec<([u8; 3], [u8; 3])>,
}

impl ratatui::widgets::Widget for &Halfblocks {
    fn render(self, area: Rect, buf: &mut ratatui::buffer::Buffer) {
        let w = area.width.min(self.width);
        let h = area.height.min(self.height);
        for y in 0..h {
            for x in 0..w {
                let i = usize::from(y) * usize::from(self.width) + usize::from(x);
                let Some(&([tr, tg, tb], [br, bg, bb])) = self.cells.get(i) else {
                    return;
                };
                if let Some(cell) = buf.cell_mut((area.x + x, area.y + y)) {
                    cell.set_char('▀')
                        .set_fg(Color::Rgb(tr, tg, tb))
                        .set_bg(Color::Rgb(br, bg, bb));
                }
            }
        }
    }
}

/// One unspent output as the `/outputs` pane lists it.
///
/// The key image is the identity: a rescan can renumber the wallet's
/// output list, but not the coin. The screen keeps only these fields so
/// the render loop never needs the wallet lock.
#[derive(Clone)]
pub struct OutputRow {
    pub key_image: [u8; 32],
    pub amount: u64,
    pub height: u64,
    pub subaddress: Option<(u32, u32)>,
    pub frozen: bool,
    /// The name this coin was given, if any. Keyed by key image in the
    /// wallet, so a rescan that renumbers the list does not move it.
    pub label: String,
}

/// Snapshot of wallet state for rendering (updated by the worker).
#[derive(Default, Clone)]
pub struct WalletView {
    pub loaded: bool,
    pub address: String,
    pub active_account: u32,
    pub account_label: Option<String>,
    pub balance: u64,
    pub unlocked: u64,
    pub scanned: u64,
    /// A two-phase scan still has a gap, so the balance is provisional.
    pub partial: bool,
    pub phase: ScanPhase,
    /// Percent of the region being scanned, not of the whole chain: the
    /// near-tip pass is a fraction of a percent of it, and `scanned`
    /// stalls while that pass runs, so either would read as stuck at 0%.
    pub scan_pct: u16,
    pub tip: u64,
    /// When `tip` was read from the node. `None` until one answers.
    pub tip_seen: Option<Instant>,
    /// Measured scan speed in blocks per second; 0 until two readings
    /// have shown the chain move. Smoothed, so it does not flicker.
    pub rate: f64,
    /// Whether `rate == 0` has been measured, as opposed to not measured
    /// yet: the first second of a scan must not be called stalled, and a
    /// scan that really has stopped must be.
    pub rate_known: bool,
    /// Time left in the region being scanned, derived from `rate`. None
    /// while the speed is unknown or the wallet is caught up.
    pub eta: Option<Duration>,
    pub history: Vec<HistoryRow>,
    /// Unspent balance per address, main first when it holds the most.
    /// Only addresses holding funds, so the list stays short.
    pub holdings: Vec<AddressBalance>,
    /// Full address string for the selected history row's own side of the
    /// transfer, derived once per frame: one curve multiplication per row
    /// would be wasted on a list nobody opened.
    pub selected_address: Option<String>,
    /// The address the receive pane is offering: the subaddress the user
    /// picked, or the newest one handed out. Empty before a wallet loads
    /// and when nothing has been issued.
    pub receive_address: String,
    /// Receive addresses by minor: index 0 is the main address, then the
    /// account-0 subaddresses. Cached so switching the receive pane never
    /// waits for the wallet lock a scan holds while applying a batch.
    pub receive_addresses: Vec<String>,
    /// How many subaddresses this wallet has handed out, so the pane can
    /// say which of them is on screen.
    pub issued: u32,
    /// The highest subaddress index that exists at all: handed out here,
    /// or already in use on chain — a CLI wallet's addresses are walkable
    /// too, so one of them can be reused instead of minting a new one.
    pub known: u32,
    /// Rows the wallet has, before `/find` narrows the list. The card
    /// says "3 of 40" so a filter never looks like a lost history.
    pub history_total: usize,
    /// Subaddress names, by `(account, minor)`. The receive pane walks
    /// addresses by index, so it needs the whole map rather than the
    /// names that happened to reach a history row.
    pub labels: std::collections::HashMap<(u32, u32), String>,
    /// Unspent outputs for the `/outputs` pane, newest first.
    pub outputs: Vec<OutputRow>,
    /// What the frozen outputs are worth, so the pane can say it without
    /// summing rows the renderer already has.
    pub frozen_balance: u64,
    /// Whether fiat quoting is currently enabled (`sh.fiat.is_some()`),
    /// even before the first quote arrives from the network. Used by the
    /// footer hint so `f` never advertises `f fiat on` while fiat is already
    /// enabled and fetching.
    pub fiat_on: bool,
    /// `1 XMR ≈ $123.40`, already formatted. Display only: a fiat number
    /// never sizes a send, so it is a string here rather than money.
    pub fiat: Option<String>,
    /// The same rate applied to `balance`, `≈ $1,234.56`, already
    /// formatted. `None` when the price is off or the balance is zero,
    /// so the hero does not stack a second meaningless `≈ $0.00`.
    pub fiat_balance: Option<String>,
    /// The raw XMR quote, kept alongside the formatted strings because
    /// the swap amounts are only known at draw time. Display only, like
    /// the two above.
    pub xmr_price: Option<price::Price>,
}

/// What the activity list is ordered by. Display only: the wallet's own
/// history is never re-ordered or re-saved, so changing this changes the
/// screen and nothing else.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum HistSort {
    #[default]
    Date,
    Amount,
    /// Worth in fiat. Every row is priced from the one quote on screen, so
    /// this is the same order as `Amount`; the key exists so the `fiat`
    /// column's arrow and `/sort fiat` mean what they say rather than
    /// silently pointing at another column.
    Fiat,
    Address,
    /// Grouped by incoming/outgoing, with the date as the tie-break
    /// inside each group: `+` is the front rank ascending.
    Direction,
}

impl HistSort {
    pub fn label(self) -> &'static str {
        match self {
            HistSort::Date => "date",
            HistSort::Amount => "amount",
            HistSort::Fiat => "fiat",
            HistSort::Address => "address",
            HistSort::Direction => "direction",
        }
    }

    /// `/sort <word>`. `newest`/`oldest` are readable answers to "order
    /// by what?", so they are accepted as dates rather than refused.
    pub fn from_arg(arg: &str) -> Option<Self> {
        match arg.to_lowercase().as_str() {
            "date" | "time" | "newest" | "oldest" | "when" => Some(HistSort::Date),
            "amount" | "value" | "size" => Some(HistSort::Amount),
            "fiat" | "worth" | "fiat value" => Some(HistSort::Fiat),
            "address" | "addr" | "subaddress" => Some(HistSort::Address),
            "direction" | "dir" | "in/out" | "inout" | "kind" => Some(HistSort::Direction),
            _ => None,
        }
    }

    fn next(self) -> Self {
        match self {
            HistSort::Date => HistSort::Amount,
            HistSort::Amount => HistSort::Fiat,
            HistSort::Fiat => HistSort::Address,
            HistSort::Address => HistSort::Direction,
            HistSort::Direction => HistSort::Date,
        }
    }
}

/// A clickable region on the last frame.
///
/// `draw` takes `&self` and has no way to give the event loop a widget
/// tree back, so every surface that can be clicked records its rects
/// while drawing. A rect that was not drawn this frame cannot be hit,
/// which is the guarantee that matters: the pointer can never act on a
/// row that is not on screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    /// Row of the open `/` palette: click runs that command.
    Menu(usize),
    /// Row of the activity table: click selects, click again opens.
    HistoryRow(usize),
    /// Column header of the activity table: click orders by it.
    HistorySort(HistSort),
    /// Row of the `/theme` picker.
    Theme(usize),
    /// Row of the `/lang` picker.
    Lang(usize),
    /// Row of the `/fee` picker.
    Fee(usize),
    /// Row of the `/network` picker.
    Network(usize),
    /// Row of the `/account` picker.
    Account(usize),
    /// Row of the `/fiat` picker.
    Fiat(usize),
    /// The picker's sort toggle and pin action, in its hint row.
    FiatSort,
    FiatPin,
    /// The ★/☆ in front of a fiat row: pin or unpin that row
    /// without quoting it.
    FiatStar(usize),
    /// The node row on the lock screen's card or form: the door to the
    /// list, not a row in it.
    NodeList,
    /// Row of the node list.
    Node(usize),
    /// Top navigation tab: click switches pane.
    Tab(Pane),
    /// Row of the swap pane's asset list (ticker + chain).
    Asset(usize),
    /// Row of the swap pane's receive-to list, including the row that
    /// hands out a new subaddress.
    Payout(usize),
    /// Row of the send pane's inline `from` subaddress selector.
    SendSource(usize),
}

/// What a click wants done that needs the event loop: running a command,
/// saving a theme, or dialling a node.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Click {
    /// A click on the `/lang` list applies that language.
    Lang(usize),
    /// A click on the `/fee` list applies that priority.
    Fee(usize),
    /// A click on the `/network` list applies that network.
    Network(usize),
    /// A click on the `/account` list switches to or creates an account.
    Account(usize),
    /// Run the palette command now highlighted (`App::menu_sel`).
    Menu,
    /// Keep the theme at this index, which is also the current preview.
    Theme(usize),
    /// Quote the currency at this index.
    Fiat(usize),
    /// Toggle the fiat list between its ordered and A–Z views.
    FiatSort,
    /// Pin or unpin the highlighted fiat row.
    FiatPin,
    /// Open the node list.
    NodeList,
    /// Dial the node now highlighted (`App::node_sel`).
    Node,
    /// Take the asset now highlighted into its side of the pair.
    Asset,
    /// Take the receive-to choice now highlighted, which may be "new
    /// subaddress" and so needs the wallet.
    Payout,
}

#[derive(Clone)]
pub struct HistoryRow {
    pub kind: char, // '+' in, '-' out
    pub height: u64,
    pub amount: u64,
    /// This transaction's worth at the historical rate at its block
    /// time, already formatted (`CA$144.32`). `None` when the price is
    /// off or no rate was found, so a row says nothing rather than
    /// guessing at a rate or printing zero.
    pub fiat: Option<String>,
    /// The same worth as a number, for sorting the `fiat` column.
    pub fiat_value: Option<f64>,
    pub tx_hash: String,
    pub label: String,
    /// `(account, minor)` of the subaddress involved, or None for the
    /// main address: where an incoming payment arrived, or which
    /// subaddress an outgoing one spent from.
    pub subaddress: Option<(u32, u32)>,
    /// The name this wallet has for that subaddress, if any. Copied into
    /// the row so the table can paint `sub 3 rent` without holding the
    /// wallet open while it draws.
    pub sub_name: Option<String>,
    /// Block time in Unix seconds; 0 when the file predates keeping it.
    pub time: u64,
    /// What a send this wallet built paid. None for anything that
    /// arrived here, or was recorded before fees were kept.
    pub fee: Option<u64>,
    /// The signed transaction, hex, for a send this wallet built.
    pub raw: Option<String>,
    /// The per-transaction secret key, hex, for a send this wallet built.
    /// It is what a proof is made of, and only the sender can show it.
    pub tx_key: Option<String>,
    /// What the person wrote about this transaction.
    pub note: Option<String>,
}

impl HistoryRow {
    /// Broadcast but not yet in a block. Height 0 is the wallet's own
    /// marker for that; no payment can arrive in block 0.
    pub fn pending(&self) -> bool {
        self.height == 0
    }

    /// `sub 3`, `1/12`, or `main`: leaving the main address blank made a
    /// row that arrived on it indistinguishable from one whose address
    /// was never recorded.
    pub fn sub_label(&self) -> String {
        wallet::sub_label_named(self.subaddress, self.sub_name.as_deref())
    }
}

/// Whether an activity row answers a `/find` query.
///
/// Every column the table shows is searchable, plus the note: a memo is
/// usually the reason someone filters, and the narrow table has no room
/// for it. Matching is a lowercase substring on purpose — a person typing
/// `rent` should not have to think about globs.
pub fn history_matches(row: &HistoryRow, query: &str) -> bool {
    let q = query.trim();
    if q.is_empty() {
        return true;
    }
    // Allocation-free in the common case. The old version lowercased the
    // query and every field: five fresh `String`s per row, re-done on
    // every keystroke re-filter. ASCII (hashes, heights, amounts, most
    // labels) compares byte-wise ignoring case; non-ASCII falls back to
    // the exact old `to_lowercase().contains(..)` semantics. Height and
    // amount are formatted into stack buffers, not `String`s.
    let mut hbuf = [0u8; 20];
    let mut abuf = [0u8; 40];
    history_contains_ci(&row.tx_hash, q)
        || history_contains_ci(&row.label, q)
        || history_contains_ci(&row.sub_label(), q)
        || history_contains_ci(history_u64_dec(row.height, &mut hbuf), q)
        || history_contains_ci(history_xmr_short(row.amount, &mut abuf), q)
        || row
            .note
            .as_deref()
            .is_some_and(|n| history_contains_ci(n, q))
}

fn history_contains_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let (h, n) = (haystack.as_bytes(), needle.as_bytes());
        return h.len() >= n.len() && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn history_u64_dec(mut v: u64, buf: &mut [u8; 20]) -> &str {
    let mut end = buf.len();
    loop {
        end -= 1;
        buf[end] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    std::str::from_utf8(&buf[end..]).expect("digits are ascii")
}

fn history_xmr_short(pico: u64, buf: &mut [u8; 40]) -> &str {
    // `wallet::format_xmr_short` semantics, stack-allocated.
    let whole = pico / 1_000_000_000_000;
    let mut frac = pico % 1_000_000_000_000;
    let mut digits = [b'0'; 12];
    for slot in digits.iter_mut().rev() {
        *slot = b'0' + (frac % 10) as u8;
        frac /= 10;
    }
    let mut frac_end = 12;
    while frac_end > 0 && digits[frac_end - 1] == b'0' {
        frac_end -= 1;
    }
    let mut wbuf = [0u8; 20];
    let whole_s = history_u64_dec(whole, &mut wbuf);
    let n = whole_s.len();
    buf[..n].copy_from_slice(whole_s.as_bytes());
    if frac_end == 0 {
        return std::str::from_utf8(&buf[..n]).expect("digits are ascii");
    }
    buf[n] = b'.';
    buf[n + 1..n + 1 + frac_end].copy_from_slice(&digits[..frac_end]);
    std::str::from_utf8(&buf[..n + 1 + frac_end]).expect("digits are ascii")
}

/// Block explorer for a transaction on `network_idx`'s chain.
///
/// Pure, so the detail screen and the `o` key cannot disagree about where
/// a link goes. Testnet has no explorer this program will guess at: a URL
/// that answers 404 is worse than saying there isn't one.
pub fn explorer_url(network_idx: usize, tx_hash: &str) -> Option<String> {
    let host = match network_idx.min(2) {
        0 => "xmrchain.net",
        1 => "stagenet.xmrchain.net",
        _ => return None,
    };
    Some(format!("https://{host}/tx/{tx_hash}"))
}

/// First and last eight characters of an address: the one check a person
/// can actually make. Ninety-five base58 characters are not compared by
/// eye, and a swapped clipboard cannot keep both ends of the real one.
///
/// The string as shown is the input, not a hash: another tool — or the
/// payer reading their own screen — must be able to compute the same
/// eight characters without this program.
pub fn address_fingerprint(addr: &str) -> Option<String> {
    let s = addr.trim();
    if s.chars().count() < 20 {
        return None;
    }
    let head: String = s.chars().take(8).collect();
    let tail: String = s
        .chars()
        .rev()
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Some(format!("{head}…{tail}"))
}

/// The calendar in the computer's timezone, which is what screens read:
/// the chain stores UTC seconds, but the person reading a row keeps
/// their own clock.
pub(crate) use xmrtui_core::time::local_parts;

/// `11-14 22:13` for the activity column: short enough to sit beside the
/// amount, and a year is visible in the detail view.
fn local_short(secs: u64) -> String {
    let (_, month, day, hour, minute) = local_parts(secs);
    format!("{month:02}-{day:02} {hour:02}:{minute:02}")
}

/// `2023-11-14 22:13 local`. Block times are UTC on chain; the screen
/// shows them on the same clock as the rest of the terminal.
fn local_long(secs: u64) -> String {
    let (year, month, day, hour, minute) = local_parts(secs);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} local")
}

/// A date for a row that has none: an old file, not January 1970.
fn history_date(time: u64) -> String {
    if time == 0 {
        "unknown".to_string()
    } else {
        local_short(time)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnlockMode {
    Create,
    Restore,
    Open,
}

/// Scan speed, measured rather than assumed.
///
/// Samples are `(done, total)` of the phase being scanned, and they
/// arrive in bursts: the wallet lock is held for a whole batch, so
/// `refresh_view` can only read the cursor between batches. The
/// instantaneous rate is folded into an exponential average weighted by
/// the sample's own age, so a 20-second gap and a 0.1-second gap carry
/// their correct shares — one slow batch does not read as "0 blk/s",
/// and a stalled scan decays to "no estimate" instead of keeping its
/// best speed forever.
struct ScanRate {
    phase: Option<ScanPhase>,
    done: u64,
    at: Instant,
    per_sec: f64,
    /// A sample wide enough to mean something has landed. Before it, a
    /// rate of 0 is "not measured", not "stalled".
    measured: bool,
}

impl Default for ScanRate {
    fn default() -> Self {
        Self {
            phase: None,
            done: 0,
            at: Instant::now(),
            per_sec: 0.0,
            measured: false,
        }
    }
}

impl ScanRate {
    /// Fold one reading of `done` (blocks finished in the current
    /// phase) into the average. A phase change or a cursor that moved
    /// backwards is a different scan: the old speed says nothing about
    /// it, so the estimate starts over rather than carrying across.
    fn sample(&mut self, now: Instant, phase: ScanPhase, done: u64) {
        let dt = now.saturating_duration_since(self.at).as_secs_f64();
        if self.phase != Some(phase) || done < self.done {
            self.phase = Some(phase);
            self.done = done;
            self.at = now;
            self.per_sec = 0.0;
            self.measured = false;
            return;
        }
        // No movement is a reading too: it is how a stall pulls the
        // average down. `done` only ever climbs here.
        let inst = if done > self.done && dt > 0.0 {
            (done - self.done) as f64 / dt
        } else {
            0.0
        };
        self.done = done;
        self.at = now;
        // A second is enough to tell slow from stopped; a frame's worth of
        // samples is not, and calling that stalled was the false alarm.
        if dt >= 1.0 {
            self.measured = true;
        }
        if dt <= 0.0 {
            return;
        }
        // The first movement after a reset is the only honest sample
        // there is; damping it would report a speed several times too
        // low for the first half minute of a restore.
        self.per_sec = if self.per_sec <= 0.0 {
            inst
        } else {
            let alpha = 1.0 - (-dt / RATE_TAU).exp();
            self.per_sec + alpha * (inst - self.per_sec)
        };
    }
}

/// `120 blk/s`, `1.5 blk/s`. Below ten the fraction is the difference
/// between a two-minute wait and a three-minute one, and a slow scan is
/// exactly where the estimate is read.
pub fn rate_text(rate: f64) -> String {
    if rate < 10.0 {
        format!("{rate:.1} blk/s")
    } else {
        format!("{rate:.0} blk/s")
    }
}

/// `45s`, `4m 20s`, `1h 12m`, `3d 4h`. Whole units only: a scan is not
/// read to the second, and a trailing `0s` on an hour is noise.
/// A byte count in the units a chain database is actually read in.
pub fn size_text(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.1} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.0} MiB", b / MIB)
    } else {
        format!("{} KiB", bytes / 1024)
    }
}

pub fn eta_text(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s}s")
    } else if s < 3_600 {
        match s % 60 {
            0 => format!("{}m", s / 60),
            r => format!("{}m {r}s", s / 60),
        }
    } else if s < 86_400 {
        match (s % 3_600) / 60 {
            0 => format!("{}h", s / 3_600),
            m => format!("{}h {m}m", s / 3_600),
        }
    } else {
        match (s % 86_400) / 3_600 {
            0 => format!("{}d", s / 86_400),
            h => format!("{}d {h}h", s / 86_400),
        }
    }
}

/// A command screen. The dashboard is not one of these: `/` is the
/// only way onto one, and esc is the only way back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Balance,
    Send,
    Receive,
    Swap,
    Node,
    /// The Cuprate child this binary can run: state, height and where its
    /// chain and log live, on one screen instead of a table row.
    Local,
    /// Solo mining: the template being searched, the hashrate, and the
    /// blocks this run has found, on one screen.
    Miner,
    Outputs,
    Debug,
}

/// The tab row: number key, screen name in `lang`, screen. One list for the
/// draw, the click targets and the width the row needs.
pub(crate) fn tab_spec(lang: crate::i18n::Lang) -> [(&'static str, &'static str, Pane); 8] {
    [
        ("1", crate::i18n::t_for(lang, "tab.wallet"), Pane::Balance),
        ("2", crate::i18n::t_for(lang, "tab.send"), Pane::Send),
        ("3", crate::i18n::t_for(lang, "tab.receive"), Pane::Receive),
        ("4", crate::i18n::t_for(lang, "tab.swap"), Pane::Swap),
        ("5", crate::i18n::t_for(lang, "tab.outputs"), Pane::Outputs),
        ("6", crate::i18n::t_for(lang, "tab.node"), Pane::Node),
        ("7", crate::i18n::t_for(lang, "tab.local"), Pane::Local),
        ("8", crate::i18n::t_for(lang, "tab.miner"), Pane::Miner),
    ]
}

/// Display width the whole tab row needs, dividers included. A tab is drawn
/// as `" {num} {name} "`; the width comes from the rendered line, not from
/// `chars().count()`, because a CJK name is two cells per character.
pub(crate) fn tabs_width(lang: crate::i18n::Lang) -> u16 {
    let spec = tab_spec(lang);
    let tabs: u16 = spec
        .iter()
        .map(|(num, name, _)| Line::from(format!(" {num} {name} ")).width() as u16)
        .sum();
    tabs + spec.len() as u16 - 1
}

/// Longest paste an input field accepts. A 25-word seed is ~200 chars;
/// anything past this is a clipboard accident, not a value.
const PASTE_MAX: usize = 8 * 1024;

/// Whether this binary can mix a seed passphrase into the spend key. Off
/// by default because it needs CryptoNight, i.e. a C compiler at build
/// time; a build without it must not pretend the field does anything.
fn passphrase_supported() -> bool {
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
    origin: usize,
}

#[derive(Clone, Copy)]
pub struct FeePicker {
    pub sel: usize,
    /// Priority in use when the picker opened; esc puts it back.
    origin: usize,
}

#[derive(Clone, Copy)]
pub struct NetworkPicker {
    pub sel: usize,
    /// Network in use when the picker opened; esc puts it back.
    origin: usize,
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
    current: Option<&'static str>,
    /// What has been typed to narrow the list. Fifty rows is a scroll and
    /// a guess; three letters is a row and Enter.
    query: String,
    /// `s`: the same rows in a different order. False is the ordered list
    /// the section describes (dollar, pins, table); true is code A–Z.
    alpha: bool,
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
fn host_text(host: &str) -> String {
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
fn char_chunks(s: &str, w: usize) -> Vec<String> {
    let w = w.max(1);
    let chars: Vec<char> = s.chars().collect();
    chars.chunks(w).map(|c| c.iter().collect()).collect()
}

/// `842ms` / `1.8s` — a number that fits the probe column and reads at a
/// glance; nobody needs millisecond precision on a second-long dial.
fn ms_text(ms: u64) -> String {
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
fn asset_color(ticker: &str) -> Option<Color> {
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
fn theme_color(r: u8, g: u8, b: u8) -> Color {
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

fn luminance((r, g, b): (u8, u8, u8)) -> f64 {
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
fn fiat_style(code: &str) -> Style {
    let st = match fiat_color(code) {
        Some(c) => Style::default().fg(c),
        None => theme::text(),
    };
    st.add_modifier(Modifier::BOLD)
}

/// A ticker in its coin's colour, bold: the colour alone is decoration on
/// a monochrome theme, the weight is what makes it read.
fn asset_style(ticker: &str) -> Style {
    let st = match asset_color(ticker) {
        Some(c) => Style::default().fg(c),
        None => theme::text(),
    };
    st.add_modifier(Modifier::BOLD)
}

/// First letter up, rest as it is: `wownero` becomes `Wownero`, and a
/// string that already starts upper-case is left alone.
fn title_case(s: &str) -> String {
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

/// One line of the debug console. Notices used to overwrite each
/// other; the console is the only place the history survives.
struct LogLine {
    at: String,
    sev: Severity,
    text: String,
}

const LOG_MAX: usize = 200;

/// Footer status: transient, severity-coloured, right-aligned so it
/// never steals a row from a pane.
struct Status {
    text: String,
    sev: Severity,
    at: Option<Instant>,
    last: String,
}

pub struct App {
    pub unlocked: bool,
    pub should_quit: bool,
    /// Active pane once a wallet is open.
    pub pane: Pane,
    /// Pane replacing the unlock form (the node picker — `/node` has to
    /// work before a wallet exists).
    pub lock_pane: Option<Pane>,
    pub show_help: bool,
    pub unlock_mode: UnlockMode,
    /// The create/open/restore form. Off until a `/` command asks for it,
    /// so the first screen is the dashboard and not a form.
    pub form_open: bool,
    pub focus: Option<Focus>,
    /// `/` prompt (owns the keyboard when no field is focused).
    pub prompt: String,
    /// Inline label editor on the receive pane: the subaddress being
    /// named, with the text living in `prompt`. `r` starts it, Enter
    /// saves and esc leaves the name as it was — no `/name` prefix to
    /// type and no command line in the way.
    pub naming: Option<u32>,
    /// The coin being named on `/outputs`, while `prompt` holds the text.
    /// Kept apart from `naming` because a coin is identified by key image
    /// and a subaddress by index.
    pub out_naming: Option<[u8; 32]>,
    pub menu_sel: usize,
    pub hist_sel: usize,
    /// Activity ordering (display only) and whether it runs largest or
    /// newest first.
    pub hist_sort: HistSort,
    pub hist_desc: bool,
    /// `/find`: the activity list is narrowed to rows whose columns (or
    /// note) contain this. `None` is the whole list, which is why it is
    /// not an empty string — clearing and filtering by "" are the same
    /// gesture but only one of them should paint a filter in the title.
    pub hist_filter: Option<String>,
    pub show_tx: bool,
    /// Hide every amount, balance and address on screen. Display only and
    /// not persisted: it is for the screen someone else can see — a
    /// screen share, a photo, a shop counter — so it starts off each run
    /// rather than leaving a wallet that looks empty by default.
    pub stealth: bool,
    /// Which subaddress the receive pane shows. `None` follows the newest
    /// one handed out, so opening the app after giving an address out
    /// offers that address again rather than the main one. 0 is main.
    pub receive_index: Option<u32>,
    /// `/request <xmr>`: the amount the receive pane's QR asks for, in
    /// piconero. A request is an invitation, not wallet state, so it
    /// lives here rather than in the file and dies with the session.
    pub recv_amount: Option<u64>,
    pub quote_sel: usize,
    pub node_sel: usize,
    /// The node list's network filter: `None` shows every network,
    /// `Some(idx)` only that one. A view of the catalogue rather than a
    /// claim about the open network, so it starts showing all of them.
    pub node_net: Option<usize>,
    /// Open `/themes` list, if any. Takes the arrows and Enter.
    pub theme_picker: Option<ThemePicker>,
    pub lang_picker: Option<LangPicker>,
    /// Open `/fee` list, if any. Takes the arrows and Enter.
    pub fee_picker: Option<FeePicker>,
    /// Open `/network` list, if any. Takes the arrows and Enter.
    pub network_picker: Option<NetworkPicker>,
    pub account_picker: Option<AccountPicker>,
    pub keys_auth: Option<KeysAuth>,
    pub keys_card: Option<KeysCard>,
    /// Bottom-up split debug drawer (toggled with `` ` ``) so live logs
    /// stay visible beneath the active pane.
    pub debug_drawer: bool,
    /// Open `/fiat` list, if any. Takes the arrows and Enter.
    pub fiat_picker: Option<FiatPicker>,
    /// The address book for this network, as last read from disk. It is
    /// reloaded when the picker opens and after every add/remove, so a
    /// second terminal editing the file is not fought over.
    pub contacts: Vec<contacts::Contact>,
    /// Open `/contact` list, if any. Takes the arrows and Enter.
    pub contact_picker: Option<ContactPicker>,
    /// The new-contact form (`a` in the list), if open. Modal while it
    /// is up: the name and address are buffers, so no shortcut fires.
    pub contact_add: Option<ContactForm>,
    /// The swap form's asset list, when it is open. It owns the keyboard:
    /// a letter typed here is a search, not a ticker in the field behind.
    pub asset_picker: Option<AssetPicker>,
    /// The swap form's receive-to list, when it is open.
    pub payout_picker: Option<PayoutPicker>,
    /// The catalogue of assets and chains the list is drawn from. The
    /// built-in copy is there from the first frame so the list is never
    /// empty; a fetch replaces it with what the service offers today.
    pub swap_assets: Vec<swap::Asset>,
    /// Whether the catalogue has been asked for already. One read per run
    /// is enough: the list of chains does not change by the minute.
    pub swap_assets_fetched: bool,
    /// Cached fiat price for the current swap sell coin (lowercase ticker, price),
    /// so typing `$10` or `10 usd` works when selling BTC, ETH, LTC, USDT, etc.
    pub swap_sell_price: Option<(String, price::Price)>,
    /// Cached `XMR/<currency>` quote when typing a non-default fiat currency in `/send`.
    pub send_fiat_price: Option<price::Price>,
    /// Currencies pinned to the top of that list, in the order they were
    /// pinned. A preference, not wallet state: it is read from disk at
    /// startup and written back by `p`, like the theme.
    pub fiat_favorites: Vec<&'static str>,
    /// Open `/password` card, if any. Takes the whole keyboard: a
    /// password typed into a hidden pane would be a bug, not a shortcut.
    pub pw_change: Option<PasswordChange>,
    /// Open `/seed` card, if any. Modal for the same reason as the
    /// password card: what it holds opens the wallet.
    pub seed_card: Option<SeedCard>,
    pub delete_account_card: Option<DeleteAccountCard>,
    /// `/rm` or `/rename` (or `d`/`r` on the shelf): ask for the file
    /// password before deleting or renaming the wallet file.
    pub wallet_file_card: Option<WalletFileCard>,
    /// The words `/seed` revealed, shown until the card closes.
    pub seed_words: Option<Zeroizing<String>>,
    /// The `/request` amount card, if open. Modals own the keyboard, so
    /// this sits with the password card rather than with the pane state.
    pub request_card: Option<RequestCard>,
    /// `/donate`: how much to tip, the project's address, and its QR. A
    /// card and not a pane because the address is not the person's to
    /// choose; Enter hands the tip to the normal send review.
    pub donate_card: Option<DonateCard>,
    /// `a` in the Nodes card: a host/URL plus optional username/password.
    pub add_node: Option<AddNode>,
    /// `~/.xmrtui/wallets` listing for the /open picker.
    pub wallet_files: Vec<String>,
    pub wallet_sel: usize,
    // unlock buffers
    pub u_name: String,
    pub u_password: Zeroizing<String>,
    /// Seed offset, not the file password. Empty = a plain seed.
    pub u_passphrase: Zeroizing<String>,
    pub u_seed: Zeroizing<String>,
    pub u_height: String,
    pub u_daemon: String,
    pub network_idx: usize,
    // send buffers
    pub s_addr: String,
    pub s_amount: String,
    /// `/send … from <subaddress>` or the send form's from field: empty
    /// means the aggregate wallet, otherwise `main`, `N`, or `account/minor`.
    pub s_from: String,
    /// The batch form: one row per recipient, entered with `/send +`.
    /// The single form above stays the default, so one payee reads the
    /// same as it always has.
    pub s_multi: bool,
    pub s_rows: Vec<SendRow>,
    /// `/sweep`: the form prices the whole wallet to one address, so
    /// there is no amount to type.
    pub sweeping: bool,
    /// `/sweep … below <xmr>`: only outputs at or below this size. `None`
    /// sweeps everything unlocked.
    pub sweep_below: Option<u64>,
    /// `/sweep … tx <txid>`: only the outputs created by this transaction.
    /// `None` sweeps every unlocked output (within `sweep_below`).
    pub sweep_tx: Option<[u8; 32]>,
    /// Row the cursor is on. Only the selected row takes typing, which
    /// is what makes a batch editable line by line.
    pub s_row: usize,
    /// Row highlighted in the `/outputs` pane.
    pub out_sel: usize,
    /// Key images picked to fund the next send. Session state, not wallet
    /// state: it is an intention about one transaction, and a restart is
    /// a different intention.
    pub out_picked: std::collections::HashSet<[u8; 32]>,
    pub send_confirm: Option<SendConfirm>,
    /// Wallet password typed on the send review screen to authorize broadcast.
    pub s_password: zeroize::Zeroizing<String>,
    /// The unsigned transaction the quote was built from. Enter signs
    /// this, so the fee on screen is the fee paid even if the node's
    /// rate moved in between.
    pub send_prebuilt: Option<wallet::SendDraft>,
    /// Priority the next quote and send are built at. `/fee` sets it; it
    /// survives pane changes because it is a standing preference, not
    /// part of one transaction.
    pub fee_level: wallet::FeeLevel,
    // swap
    pub swap: SwapState,
    // node
    pub node_url: String,
    pub daemon: DaemonState,
    /// Results of the last `r` re-test in the Node pane, keyed by URL so a
    /// network switch simply leaves stale rows unused rather than
    /// pairing an answer with the wrong host.
    pub node_health: Vec<NodeHealth>,
    /// A re-test is in flight: untested rows show a placeholder rather
    /// than "offline".
    pub node_testing: bool,
    /// How daemons are reached (`/set tor`). Read once at start and kept
    /// in step by the command, so the chrome does not stat a file every
    /// frame.
    pub tor: tor::Mode,
    /// Whether the proxy is up and how far its bootstrap has got. Polled
    /// off the event loop; a draw only reads it.
    pub tor_state: TorState,
    /// A Cuprate child is running from this binary, and the height its own
    /// RPC last reported. Kept apart from `daemon.height` because that one
    /// belongs to whichever node the wallet is dialled to — which, while a
    /// started node catches up, is deliberately still the remote.
    pub local_running: bool,
    /// The node running now is this app's own child, not a unit under
    /// systemd. It decides which log the pane points at: a child's stdout is
    /// redirected to a file, a service's output goes to the journal.
    pub local_child: bool,
    /// The unit systemd reports running for the open network. A service also
    /// answers `get_info`, so the pane shows the same numbers for it.
    pub local_service_active: bool,
    pub local_tip: Option<u64>,
    /// Why the child's RPC last gave no height, and how long it has been up.
    /// A running node that has not answered is not "starting" for ever: the
    /// pane quotes the error and the age instead.
    pub local_error: Option<String>,
    pub local_up: Option<Duration>,
    /// The child's own answer to `get_info`: peers, sync state, database
    /// size and version. `None` until its RPC says something; a running
    /// node with no answer shows the error and the age instead.
    pub local_info: Option<local::LocalInfo>,
    /// Blocks per second over the last height measurement, for the pane.
    pub local_rate: f64,
    /// The tail of the child's log, newest last: the only place its steps
    /// (peers, block download, cache init, a failed launch) are visible.
    pub local_log: Vec<String>,
    /// What systemd says about the local node's user unit. Filled by a
    /// background poll (never by a draw: a `systemctl` call is a process
    /// spawn, and a wedged user manager must not touch the event loop).
    pub local_service: local::ServiceState,
    pub bootstrap_status: String,
    pub bootstrap_ticket: Option<String>,
    /// Solo mining, as the pane shows it: whether a run is live, the
    /// template it is working, the measured hashrate, and why not when
    /// it cannot start. Filled by the miner loop, never by a draw.
    pub miner_running: bool,
    /// Stratum pool `host:port` when pool mining, `None` for solo daemon mining.
    pub miner_pool: Option<String>,
    pub miner_threads: usize,
    pub miner_height: Option<u64>,
    pub miner_difficulty: u128,
    pub miner_reward: u64,
    pub miner_hashrate: f64,
    pub miner_hashes: u64,
    pub miner_total_hashes: u64,
    pub miner_found: u64,
    pub miner_rejected: u64,
    pub miner_templates: u64,
    pub miner_phase: String,
    pub miner_last_block: Option<String>,
    pub miner_seed_height: u64,
    pub miner_seed_hash: [u8; 32],
    pub miner_reserved_offset: u64,
    pub miner_prev_hash: [u8; 32],
    pub miner_elapsed: Duration,
    pub miner_template_elapsed: Duration,
    pub miner_workers_alive: usize,
    pub miner_error: Option<String>,
    /// `/local` → `o`: every setting in the node's config file, editable in
    /// place. `None` while the card is closed.
    pub node_opts: Option<NodeOpts>,
    /// Dashboard mark. None = ASCII block art.
    pub logo: Option<Halfblocks>,
    /// Form side mark.
    pub logo_sm: Option<Halfblocks>,
    /// Last keystroke, click or paste. Auto-lock measures from here, not
    /// from the last frame: a spinning redraw is not someone watching.
    pub last_input: Instant,
    /// Auto-lock limit for this session; `/set lock 0` disables it.
    pub lock_after: Duration,
    /// The last incoming payment and when it landed. Drives the hero
    /// flash for a few seconds; kept until it has run its course rather
    /// than cleared on the next frame, because it is an animation.
    pub paid: Option<(u64, Instant)>,
    /// Ring the cash-register cue once per incoming payment. `/set sound
    /// off` mutes it.
    pub sound: bool,
    /// Saved preference for the local Cuprate node: `None` means this
    /// machine has never chosen, `Some(true)` prefers it at unlock,
    /// `Some(false)` starts it only on request. A chain already on disk
    /// makes local preferred even when this is `None`.
    pub local_auto: Option<bool>,
    /// A sound is due. Played by the event loop, not by a draw: a render
    /// function that played it would play it once per frame.
    pub chime: bool,
    /// The send cue is due: a send was broadcast. Kept apart from `chime`
    /// so the two events cannot be confused by a listener or a test.
    pub send_chime: bool,
    /// A desktop notification is due (OSC 777), with the amount it
    /// names. Sent by the event loop alongside the sound, and only
    /// when sound is on: `/set sound off` means no interruptions at
    /// all, not just a quieter one.
    pub notify_paid: Option<u64>,
    /// The activity row the payment alert is about, held by transaction
    /// hash so it still points at the right row after a re-sort.
    pub paid_row: Option<String>,
    /// Live wallet snapshot for rendering.
    pub view: WalletView,
    pub swap_paid_for: Option<String>,
    /// Fresh seed shown once after creation. Enter acknowledges.
    pub pending_backup: Option<Zeroizing<String>>,
    /// Deadline to emit an empty OSC 52 clipboard clear synchronously on
    /// the event loop after copying sensitive keys, seed words, or proofs.
    pub clipboard_clear_at: Option<Instant>,
    /// Whether that seed was created with a passphrase, which the backup
    /// screen has to mention: the words alone restore a different wallet.
    pub backup_passphrase: bool,
    log: Vec<LogLine>,
    /// Lines above the newest still in view. 0 = pinned to the bottom.
    log_scroll: usize,
    /// First holdings row on the receive pane, and how many rows the last
    /// frame had room for. Only the frame knows both bounds, so it clamps.
    hold_scroll: std::cell::Cell<usize>,
    hold_rows: std::cell::Cell<usize>,
    status: Status,
    /// Persistent message inside a pane — form errors must survive
    /// redraws, unlike the transient footer status.
    note: Option<(Severity, String)>,
    born: Instant,
    /// Scan speed / ETA, measured from successive `refresh_view` reads.
    scan_rate: ScanRate,
    /// Click targets recorded by the last `draw`.
    hits: RefCell<Vec<(Rect, Hit)>>,
}

impl Drop for App {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut *self.u_password);
        zeroize::Zeroize::zeroize(&mut *self.u_passphrase);
        zeroize::Zeroize::zeroize(&mut *self.u_seed);
        if let Some(ref mut words) = self.pending_backup {
            zeroize::Zeroize::zeroize(&mut **words);
        }
    }
}

/// Identifies whichever modal overlay is currently open on [`App`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayKind {
    Seed,
    Donate,
    Request,
    ContactAdd,
    Contact,
    Asset,
    Payout,
    Fiat,
    Keys,
    Account,
    Lang,
    Theme,
    Fee,
    Network,
}

impl App {
    /// The highest-priority modal overlay currently open, if any.
    /// Wallet-scoped overlays are ignored while locked so they can neither
    /// render over nor capture keys from the lock screen.
    #[must_use]
    pub fn active_overlay(&self) -> Option<OverlayKind> {
        if self.unlocked && self.seed_card.is_some() {
            Some(OverlayKind::Seed)
        } else if self.unlocked && self.donate_card.is_some() {
            Some(OverlayKind::Donate)
        } else if self.unlocked && self.request_card.is_some() {
            Some(OverlayKind::Request)
        } else if self.unlocked && self.contact_add.is_some() {
            Some(OverlayKind::ContactAdd)
        } else if self.unlocked && self.contact_picker.is_some() {
            Some(OverlayKind::Contact)
        } else if self.unlocked && self.asset_picker.is_some() {
            Some(OverlayKind::Asset)
        } else if self.unlocked && self.payout_picker.is_some() {
            Some(OverlayKind::Payout)
        } else if self.fiat_picker.is_some() {
            Some(OverlayKind::Fiat)
        } else if self.unlocked && (self.keys_card.is_some() || self.keys_auth.is_some()) {
            Some(OverlayKind::Keys)
        } else if self.unlocked && self.account_picker.is_some() {
            Some(OverlayKind::Account)
        } else if self.lang_picker.is_some() {
            Some(OverlayKind::Lang)
        } else if self.theme_picker.is_some() {
            Some(OverlayKind::Theme)
        } else if self.fee_picker.is_some() {
            Some(OverlayKind::Fee)
        } else if self.network_picker.is_some() {
            Some(OverlayKind::Network)
        } else {
            None
        }
    }

    /// Schedule an OSC 52 clipboard clear in 30 seconds on the event loop.
    pub fn arm_clipboard_clear(&mut self) {
        self.clipboard_clear_at = Some(Instant::now() + Duration::from_secs(30));
    }

    /// Close every modal overlay in one call so opening a new modal cannot
    /// leave a stale one underneath.
    pub fn close_all_overlays(&mut self) {
        self.theme_picker = None;
        self.lang_picker = None;
        self.fee_picker = None;
        self.network_picker = None;
        self.account_picker = None;
        self.keys_auth = None;
        self.keys_card = None;
        self.fiat_picker = None;
        self.contact_add = None;
        self.contact_picker = None;
        self.asset_picker = None;
        self.payout_picker = None;
        self.seed_card = None;
        self.seed_words = None;
        self.request_card = None;
        self.donate_card = None;
        self.pw_change = None;
        self.delete_account_card = None;
        self.wallet_file_card = None;
        self.node_opts = None;
        self.add_node = None;
    }
    pub fn new() -> Self {
        Self {
            unlocked: false,
            should_quit: false,
            pane: Pane::Balance,
            lock_pane: None,
            show_help: false,
            unlock_mode: UnlockMode::Create,
            form_open: false,
            focus: None,
            prompt: String::new(),
            naming: None,
            out_naming: None,
            menu_sel: 0,
            hist_sel: 0,
            hist_sort: HistSort::Date,
            hist_desc: true,
            hist_filter: None,
            show_tx: false,
            stealth: false,
            receive_index: None,
            recv_amount: None,
            quote_sel: 0,
            node_sel: 0,
            node_net: None,
            theme_picker: None,
            lang_picker: None,
            fee_picker: None,
            network_picker: None,
            account_picker: None,
            keys_auth: None,
            keys_card: None,
            debug_drawer: false,
            fiat_picker: None,
            contacts: Vec::new(),
            contact_picker: None,
            contact_add: None,
            asset_picker: None,
            payout_picker: None,
            swap_assets: swap::builtin_assets(),
            swap_assets_fetched: false,
            swap_sell_price: None,
            send_fiat_price: None,
            fiat_favorites: Vec::new(),
            pw_change: None,
            seed_card: None,
            delete_account_card: None,
            wallet_file_card: None,
            seed_words: None,
            request_card: None,
            donate_card: None,
            add_node: None,
            wallet_files: Vec::new(),
            wallet_sel: 0,
            u_name: "main".to_string(),
            u_password: Zeroizing::new(String::new()),
            u_passphrase: Zeroizing::new(String::new()),
            u_seed: Zeroizing::new(String::new()),
            u_height: String::new(),
            u_daemon: String::new(),
            network_idx: 0,
            s_addr: String::new(),
            s_amount: String::new(),
            s_from: String::new(),
            s_multi: false,
            s_rows: vec![SendRow::default()],
            sweeping: false,
            sweep_below: None,
            sweep_tx: None,
            s_row: 0,
            out_sel: 0,
            out_picked: std::collections::HashSet::new(),
            send_confirm: None,
            s_password: zeroize::Zeroizing::new(String::new()),
            send_prebuilt: None,
            fee_level: wallet::FeeLevel::default(),
            swap: SwapState {
                from: "btc".to_string(),
                to: "xmr".to_string(),
                ..Default::default()
            },
            node_url: String::new(),
            daemon: DaemonState::default(),
            node_health: Vec::new(),
            node_testing: false,
            tor: tor::mode(),
            tor_state: TorState::default(),
            local_running: false,
            local_child: false,
            local_service_active: false,
            local_tip: None,
            local_error: None,
            local_up: None,
            local_info: None,
            local_rate: 0.0,
            local_log: Vec::new(),
            local_service: local::ServiceState::default(),
            bootstrap_status: String::new(),
            bootstrap_ticket: None,
            miner_running: false,
            miner_pool: None,
            miner_threads: 0,
            miner_height: None,
            miner_difficulty: 0,
            miner_reward: 0,
            miner_hashrate: 0.0,
            miner_hashes: 0,
            miner_total_hashes: 0,
            miner_found: 0,
            miner_rejected: 0,
            miner_templates: 0,
            miner_phase: String::new(),
            miner_last_block: None,
            miner_seed_height: 0,
            miner_seed_hash: [0; 32],
            miner_reserved_offset: 0,
            miner_prev_hash: [0; 32],
            miner_elapsed: Duration::ZERO,
            miner_template_elapsed: Duration::ZERO,
            miner_workers_alive: 0,
            miner_error: None,
            node_opts: None,
            logo: None,
            logo_sm: None,
            last_input: Instant::now(),
            lock_after: LOCK_AFTER,
            paid: None,
            sound: true,
            local_auto: None,
            chime: false,
            send_chime: false,
            notify_paid: None,
            paid_row: None,
            view: WalletView::default(),
            swap_paid_for: None,
            pending_backup: None,
            clipboard_clear_at: None,
            backup_passphrase: false,
            log: Vec::new(),
            log_scroll: 0,
            hold_scroll: Default::default(),
            hold_rows: Default::default(),
            status: Status {
                text: String::new(),
                sev: Severity::Info,
                at: None,
                last: String::new(),
            },
            note: None,
            born: Instant::now(),
            scan_rate: ScanRate::default(),
            hits: RefCell::new(Vec::new()),
        }
    }

    /// Feed one reading of the scan cursor in, and store the speed and
    /// the time left on the view the chrome reads. Called from
    /// `refresh_view` once per frame the wallet lock is free.
    pub fn observe_scan(&mut self, phase: ScanPhase, done: u64, total: u64) {
        self.scan_rate.sample(Instant::now(), phase, done);
        let rate = self.scan_rate.per_sec;
        self.view.rate = if rate > RATE_FLOOR { rate } else { 0.0 };
        self.view.rate_known = self.scan_rate.measured;
        let left = total.saturating_sub(done);
        self.view.eta = if self.view.rate > 0.0 && left > 0 {
            Some(Duration::from_secs((left as f64 / rate).ceil() as u64))
        } else {
            None
        };
    }

    /// Measured speed and time left for the footer.
    /// `stalled` while a scan has not moved yet — a hidden zero reads as
    /// a missing feature. Empty once the wallet is caught up. An ETA is
    /// still only shown after a real measurement.
    fn sync_status(&self) -> Option<String> {
        let v = &self.view;
        if !self.unlocked || v.tip == 0 {
            return None;
        }
        if !v.partial && v.scanned > v.tip {
            return None;
        }
        // No measurement yet is not a stall: the first second of a restore
        // used to be labelled as one, which read as a broken sync.
        if v.rate <= 0.0 && !v.rate_known {
            return None;
        }
        let mut s = if v.rate > 0.0 {
            rate_text(v.rate)
        } else {
            "stalled".to_string()
        };
        if let Some(eta) = v.eta {
            let _ = write!(s, "  ·  eta {}", eta_text(eta));
        }
        let _ = write!(s, "  ·  scanned {}", theme::num(v.scanned));
        Some(s)
    }

    /// How long ago the node's height was read. `None` until one answers.
    fn tip_age(&self) -> Option<Duration> {
        self.view.tip_seen.map(|t| t.elapsed())
    }

    /// Whether the tip is recent enough to mean the chain head.
    ///
    /// Being past a tip is only half of "synced": against a height that
    /// was read long ago, `scanned > tip` is true forever while the chain
    /// has moved on. A claim about the head has to include the asking.
    pub fn tip_fresh(&self) -> bool {
        matches!(self.tip_age(), Some(age) if age <= TIP_FRESH)
    }

    /// Age in the chrome's own shorthand: `40s`, `4m`, `2h`.
    fn tip_age_text(&self) -> Option<String> {
        let secs = self.tip_age()?.as_secs();
        Some(if secs < 60 {
            format!("{secs}s")
        } else if secs < 3600 {
            format!("{}m", secs / 60)
        } else {
            format!("{}h", secs / 3600)
        })
    }

    pub fn network_name(&self) -> &'static str {
        ["Mainnet", "Stagenet", "Testnet"][self.network_idx.min(2)]
    }

    /// The rows the node list shows: the whole catalogue, or the one
    /// network `node_net` names.
    pub fn node_rows(&self) -> Vec<(usize, &'static nodes::Remote)> {
        nodes::all(self.network_idx, self.node_net).collect()
    }

    /// The local child runs on the open network only, so a filter for
    /// another one leaves its row out rather than offer a node for a chain
    /// the list is not showing.
    pub fn local_row_shown(&self) -> bool {
        match self.node_net {
            Some(net) => net.min(2) == self.network_idx.min(2),
            None => true,
        }
    }

    /// `n` in the node list: all → mainnet → stagenet → testnet → all. The
    /// highlight returns to the top because the rows under it are different
    /// rows now.
    pub fn cycle_node_net(&mut self) {
        self.node_net = match self.node_net {
            None => Some(0),
            Some(0) => Some(1),
            Some(1) => Some(2),
            _ => None,
        };
        self.node_sel = 0;
    }

    // -- messages --------------------------------------------------------

    /// Parse a send-form amount, which may be fiat (`$50`, `50 USD`)
    /// when a quote is loaded. Plain numbers are XMR exactly as before;
    /// a fiat-looking amount with no quote is refused here so the form
    /// can say why, instead of `not a number`.
    /// Pick the right XMR/fiat quote for a typed `/send` amount: prefers the
    /// main `xmr_price` when its currency matches, otherwise falls back to
    /// `send_fiat_price` (fetched on demand for `10 cad`, `15 usd`, `€20`, etc.).
    pub fn send_quote_for(&self, text: &str) -> Option<&price::Price> {
        let typed_ccy = price::detect_currency(text);
        if let Some(p) = self.view.xmr_price.as_ref() {
            if typed_ccy.is_none_or(|c| p.currency.eq_ignore_ascii_case(c)) {
                return Some(p);
            }
        }
        if let Some(p) = self.send_fiat_price.as_ref() {
            if typed_ccy.is_none_or(|c| p.currency.eq_ignore_ascii_case(c)) {
                return Some(p);
            }
        }
        None
    }

    pub fn parse_send_amount(text: &str, quote: Option<&price::Price>) -> Result<u64, String> {
        match quote {
            Some(p) => p.parse_amount(text),
            None if price::Price::looks_fiat(text) => {
                Err("fiat amount with no quote loaded — /fiat usd first, or type XMR".to_string())
            }
            None => wallet::parse_xmr(text),
        }
    }

    /// Parse the swap form's amount, in the *sell* coin's units.
    ///
    /// A plain number is that coin, exactly as typing it today. A fiat
    /// amount (`$50`, `50 USD`) converts through the on-screen XMR
    /// quote — but only when the coin being sold *is* XMR: the app has
    /// no BTC/USD feed, and a guessed cross-rate would quote a trade
    /// the user never asked for. Selling anything else with a fiat
    /// amount is refused naming the reason, and a fiat amount with no
    /// quote loaded is refused like the send form refuses it.
    /// Parse the swap form's amount, in the *sell* coin's units, for any
    /// sell ticker. Uses the on-screen XMR quote when selling XMR, 1:1 USD
    /// for USD stablecoins, or the cached sell-coin quote when available.
    pub fn parse_swap_amount_for(
        text: &str,
        sell_ticker: &str,
        sell_quote: Option<&(String, price::Price)>,
        xmr_quote: Option<&price::Price>,
    ) -> Result<f64, String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(0.0);
        }
        if !price::Price::looks_fiat(text) {
            return text.parse::<f64>().map_err(|_| "not a number".to_string());
        }
        let typed_ccy = price::detect_currency(text);
        if let Some((ticker, p)) = sell_quote {
            if ticker.eq_ignore_ascii_case(sell_ticker)
                && typed_ccy.is_none_or(|c| p.currency.eq_ignore_ascii_case(c))
            {
                return p.parse_coin_amount(text);
            }
        }
        if sell_ticker.eq_ignore_ascii_case("xmr") {
            if let Some(p) = xmr_quote {
                if typed_ccy.is_none_or(|c| p.currency.eq_ignore_ascii_case(c)) {
                    let pico = p.parse_amount(text)?;
                    return Ok(pico as f64 / wallet::PICO as f64);
                }
            }
            if let Some(ccy) = typed_ccy {
                return Err(format!(
                    "fetching XMR/{} price — press enter to quote, or type XMR",
                    ccy.to_uppercase()
                ));
            }
            return Err(
                "fiat amount with no quote loaded — /fiat usd first, or type XMR".to_string(),
            );
        }
        if price::is_usd_stablecoin(sell_ticker) && typed_ccy == Some("usd") {
            let usd = price::Price {
                currency: "usd".to_string(),
                per_xmr: 1.0,
                at: 0,
            };
            if let Ok(units) = usd.parse_coin_amount(text) {
                return Ok(units);
            }
        }
        if price::coingecko_id(sell_ticker).is_some() {
            let ccy = typed_ccy.unwrap_or("usd").to_uppercase();
            Err(format!(
                "fetching {}/{ccy} price — press enter to quote, or type the coin amount",
                sell_ticker.to_uppercase()
            ))
        } else {
            Err(format!(
                "no fiat price feed for {} — type the coin amount",
                sell_ticker.to_uppercase()
            ))
        }
    }

    #[cfg(test)]
    pub fn parse_swap_amount(
        text: &str,
        sell_xmr: bool,
        quote: Option<&price::Price>,
    ) -> Result<f64, String> {
        let text = text.trim();
        if text.is_empty() {
            // Zero, so callers keep saying "enter an amount first"
            // rather than calling an empty field malformed.
            return Ok(0.0);
        }
        if !price::Price::looks_fiat(text) {
            // Plain number in the sell coin's units (or an error naming
            // itself, via the f64 parse below).
            return text.parse::<f64>().map_err(|_| "not a number".to_string());
        }
        if !sell_xmr {
            return Err(
                "a fiat amount needs the XMR price of what you're selling — flip the pair, or type the coin amount"
                    .to_string(),
            );
        }
        match quote {
            Some(p) => {
                let pico = p.parse_amount(text)?;
                Ok(pico as f64 / wallet::PICO as f64)
            }
            None => {
                Err("fiat amount with no quote loaded — /fiat usd first, or type XMR".to_string())
            }
        }
    }

    /// Immediate status, always shown (command feedback, startup gfx).
    /// An incoming payment reached the screen. The footer states the
    /// amount, the hero flashes it, and the bell rings once unless it is
    /// off — three signals because any one of them is easy to miss.
    pub fn on_paid(&mut self, amount: u64, at: Instant) {
        if amount == 0 {
            return;
        }
        self.paid = Some((amount, at));
        self.flash(
            Severity::Ok,
            &format!("+{} XMR received", format_xmr_short(amount)),
        );
        self.chime |= self.sound;
        if self.sound {
            self.notify_paid = Some(amount);
        }
    }

    /// A send left the app. The footer already names the tx and the fee;
    /// the tick is the part you hear without looking at it. Broadcast is
    /// the moment, not confirmation: a block is minutes later, the person
    /// has moved on, and a cue then reads as a payment arriving.
    pub fn on_sent(&mut self) {
        self.send_chime |= self.sound;
    }

    /// Point the alert at the row it is about: the newest receive as the
    /// scan appended it. Cleared with the flash, so no row is left lit.
    pub fn note_paid_row(&mut self, rows: &[HistoryRow]) {
        if self.paid_flash().is_none() {
            self.paid_row = None;
        } else if self.paid_row.is_none() {
            self.paid_row = rows
                .iter()
                .rev()
                .find(|r| r.kind == '+')
                .map(|r| r.tx_hash.clone());
        }
    }

    /// The payment alert as it stands right now: the amount and whether
    /// this blink is the bright half. `None` once it has faded, which is
    /// also what tells the hero to use its ordinary border.
    pub fn paid_flash(&self) -> Option<(u64, bool)> {
        let (amount, at) = self.paid?;
        let age = at.elapsed();
        if age >= PAID_SHOW {
            return None;
        }
        let bright =
            age < PAID_BLINK_UNTIL && (age.as_millis() / PAID_BLINK.as_millis()).is_multiple_of(2);
        Some((amount, bright))
    }

    pub fn flash(&mut self, sev: Severity, msg: &str) {
        self.status.text = msg.to_string();
        self.status.sev = sev;
        self.status.at = if msg.is_empty() {
            None
        } else {
            Some(Instant::now())
        };
        self.status.last = msg.to_string();
        if !msg.is_empty() {
            self.push_log(sev, msg);
        }
    }

    fn push_log(&mut self, sev: Severity, msg: &str) {
        self.log.push(LogLine {
            at: clock(),
            sev,
            text: msg.to_string(),
        });
        if self.log.len() > LOG_MAX {
            self.log.remove(0);
        }
    }

    pub fn clear_log(&mut self) {
        self.log.clear();
        self.log_scroll = 0;
    }

    /// Status pushed by the worker through the shared notice channel.
    /// Only a *change* is shown, otherwise the same line re-arms its own
    /// timer every frame and never expires.
    pub fn shared_notice(&mut self, sev: Severity, msg: &str) {
        if msg != self.status.last {
            self.flash(sev, msg);
        }
    }

    /// Persistent in-pane message (form errors, stage hints).
    pub fn note(&mut self, sev: Severity, msg: impl Into<String>) {
        self.note = Some((sev, msg.into()));
    }

    pub fn clear_note(&mut self) {
        self.note = None;
    }

    pub fn note_get(&self) -> Option<(Severity, &str)> {
        self.note.as_ref().map(|(s, t)| (*s, t.as_str()))
    }

    fn status_line(&self) -> Line<'static> {
        let mut spans = Vec::new();
        let show = self
            .status
            .at
            .map(|t| t.elapsed() < Duration::from_secs(STATUS_SECS))
            .unwrap_or(false)
            && (!self.stealth || self.status.text.starts_with("stealth"));
        if show && !self.status.text.is_empty() {
            let s = &self.status;
            spans.push(Span::raw(" "));
            spans.push(Span::styled(s.sev.glyph().to_string(), s.sev.style()));
            spans.push(Span::styled(format!(" {} ", s.text), s.sev.style()));
        }
        // A notice expires after six seconds; the scan does not. The
        // speed and ETA ride on the same row so that watching a restore
        // does not depend on a message arriving.
        if let Some(sync) = self.sync_status() {
            spans.push(if spans.is_empty() {
                Span::raw(" ")
            } else {
                Span::styled(" · ", theme::rule())
            });
            spans.push(Span::styled(sync, theme::muted()));
        }
        Line::from(spans)
    }

    // -- navigation ------------------------------------------------------

    pub fn set_pane(&mut self, p: Pane) {
        self.pane = p;
        self.lock_pane = None;
        self.form_open = false;
        self.focus = None;
        self.show_tx = false;
        self.send_confirm = None;
        zeroize::Zeroize::zeroize(&mut *self.s_password);
        self.send_prebuilt = None;
        if self.pane != Pane::Send {
            // The batch form belongs to that pane; the next send starts
            // as the one-recipient form unless asked otherwise.
            self.sweeping = false;
            self.sweep_below = None;
            self.sweep_tx = None;
            self.s_multi = false;
            self.s_rows.clear();
            self.s_rows.push(SendRow::default());
            self.s_row = 0;
        }
        self.clear_note();
        self.naming = None;
        self.out_naming = None;
        self.prompt.clear();
        self.menu_sel = 0;
    }

    /// Step through the 8 tab-bar panes (`dir = 1` forward, `-1` backward),
    /// wrapping around at both ends.
    pub fn cycle_pane(&mut self, dir: i32) {
        const TABS: [Pane; 8] = [
            Pane::Balance,
            Pane::Send,
            Pane::Receive,
            Pane::Swap,
            Pane::Outputs,
            Pane::Node,
            Pane::Local,
            Pane::Miner,
        ];
        let next = match TABS.iter().position(|&p| p == self.pane) {
            Some(i) => TABS[(i as i32 + dir).rem_euclid(TABS.len() as i32) as usize],
            None => {
                if dir >= 0 {
                    TABS[0]
                } else {
                    TABS[TABS.len() - 1]
                }
            }
        };
        self.set_pane(next);
    }

    /// Lock the wallet. The caller has already dropped the wallet and
    /// its keys from `Shared`; this is the half that must not survive in
    /// the UI: an address, a balance, a half-typed send, a swap trade
    /// with a deposit address in it, and the log that named them. The
    /// name is kept so the unlock form is one password away from the
    /// same wallet.
    pub fn lock(&mut self, name: Option<String>) {
        self.unlocked = false;
        // Drop every modal overlay (including `/keys`, pickers, node opts,
        // password change, seed, and wallet/account confirmation cards) so
        // no secret or wallet-scoped overlay can survive over the lock screen.
        self.close_all_overlays();
        self.show_help = false;
        self.out_picked.clear();
        self.paid = None;
        self.paid_row = None;
        self.notify_paid = None;
        self.chime = false;
        self.send_chime = false;
        self.view = WalletView::default();
        self.send_confirm = None;
        zeroize::Zeroize::zeroize(&mut *self.s_password);
        self.send_prebuilt = None;
        self.s_addr.clear();
        self.s_amount.clear();
        self.s_from.clear();
        self.sweeping = false;
        self.sweep_below = None;
        self.sweep_tx = None;
        self.s_multi = false;
        self.s_rows = vec![SendRow::default()];
        self.s_row = 0;
        self.receive_index = None;
        self.recv_amount = None;
        self.hist_filter = None;
        self.show_tx = false;
        self.swap.rate = None;
        self.swap.trade = None;
        self.swap.message.clear();
        self.swap_paid_for = None;
        self.pane = Pane::Balance;
        self.lock_pane = None;
        // The form is open and already in open mode: the one thing a
        // lock should ask for is the password, not a choice of screen.
        self.unlock_mode = UnlockMode::Open;
        self.form_open = true;
        self.focus = Some(Focus::UPassword);
        self.naming = None;
        self.out_naming = None;
        self.prompt.clear();
        self.menu_sel = 0;
        self.clear_note();
        // Dropped whole rather than filtered for addresses: every line
        // here was written by a screen that may have named one, and a
        // filter that misses a format is a leak. The log is a session
        // diary, not a record.
        self.log.clear();
        self.status.text.clear();
        self.status.last.clear();
        zeroize::Zeroize::zeroize(&mut *self.u_password);
        zeroize::Zeroize::zeroize(&mut *self.u_passphrase);
        zeroize::Zeroize::zeroize(&mut *self.u_seed);
        self.u_daemon = self.node_url.clone();
        // The shelf behind the form is what a fresh start would show, so
        // a wallet created or renamed in this session is already on it.
        self.refresh_wallets();
        if let Some(name) = name {
            // The wallet that was open wins over the shelf's first row:
            // locking asks for that wallet's password, not for a choice.
            if let Some(i) = self.wallet_files.iter().position(|n| *n == name) {
                self.wallet_sel = i;
            }
            self.u_name = name;
        }
    }

    /// Close the wallet and return to the wallet list. Same scrubbing as
    /// [`lock`](Self::lock), but no unlock form is left up: the next step
    /// is picking a wallet from the shelf, not typing the same one's
    /// password.
    pub fn close_wallet(&mut self, name: Option<String>) {
        self.lock(name);
        self.form_open = false;
        self.unlock_mode = UnlockMode::Create;
        self.focus = None;
        self.u_name.clear();
    }

    // -- batch send ------------------------------------------------------

    /// `/password`: ask for the current password, then the new one twice.
    /// The card owns the keyboard until Enter or esc, because a change
    /// that fails has to leave the file as it was and say why.
    pub fn open_password_change(&mut self) {
        self.pw_change = Some(PasswordChange::default());
        self.focus = Some(Focus::PwCurrent);
        self.prompt.clear();
        self.clear_note();
    }

    /// Drop the card and whatever was typed into it.
    pub fn cancel_password_change(&mut self) {
        self.pw_change = None;
        self.focus = None;
        self.clear_note();
    }

    /// `/seed`: ask for the file password before printing the words.
    pub fn open_seed_card(&mut self) {
        self.seed_card = Some(SeedCard::default());
        self.seed_words = None;
        self.focus = Some(Focus::SeedPassword);
        self.prompt.clear();
        self.clear_note();
    }

    /// Show the words the password was given for. The password itself has
    /// done its job and is dropped rather than kept beside the seed.
    pub fn show_seed(&mut self, words: Zeroizing<String>) {
        if let Some(card) = self.seed_card.as_mut() {
            zeroize::Zeroize::zeroize(&mut *card.password);
        }
        self.seed_words = Some(words);
        self.focus = None;
        self.clear_note();
    }

    /// Drop the card, the words and the typed password.
    pub fn cancel_seed_card(&mut self) {
        self.seed_card = None;
        self.seed_words = None;
        self.focus = None;
        self.clear_note();
    }

    /// `/keys`: ask for the file password before revealing private view/spend keys.
    pub fn open_keys_card(&mut self) {
        self.keys_auth = Some(KeysAuth::default());
        self.keys_card = None;
        self.focus = Some(Focus::KeysPassword);
        self.prompt.clear();
        self.clear_note();
    }

    /// Show the keys after password verification succeeds, zeroizing the
    /// typed password.
    pub fn show_keys(&mut self, card: KeysCard) {
        if let Some(auth) = self.keys_auth.as_mut() {
            zeroize::Zeroize::zeroize(&mut *auth.password);
        }
        self.keys_auth = None;
        self.keys_card = Some(card);
        self.focus = None;
        self.clear_note();
    }

    /// Drop the keys password prompt, the revealed keys, and any note.
    pub fn cancel_keys_card(&mut self) {
        self.keys_auth = None;
        self.keys_card = None;
        self.focus = None;
        self.clear_note();
    }

    /// `/account delete`: ask for the file password before deleting an account.
    pub fn open_delete_account_card(&mut self, account: u32, label: Option<String>) {
        self.account_picker = None;
        self.delete_account_card = Some(DeleteAccountCard {
            account,
            label,
            password: Zeroizing::new(String::new()),
        });
        self.focus = Some(Focus::DeleteAccountPassword);
        self.prompt.clear();
        self.clear_note();
    }

    /// Drop the delete-account confirmation card and its typed password.
    pub fn cancel_delete_account_card(&mut self) {
        self.delete_account_card = None;
        self.focus = None;
        self.clear_note();
    }

    /// `/rm <name>` or `d` on the shelf: ask for the file password before
    /// deleting the wallet file.
    pub fn open_delete_wallet_card(&mut self, name: String) {
        self.open_wallet_file_card(name, WalletFileAction::Delete);
    }

    /// `/rename <old> <new>` or `r` on the shelf: ask for the source
    /// wallet's file password before renaming it.
    pub fn open_rename_wallet_card(&mut self, from: String, to: String) {
        self.open_wallet_file_card(from, WalletFileAction::Rename { to });
    }

    fn open_wallet_file_card(&mut self, name: String, action: WalletFileAction) {
        self.wallet_file_card = Some(WalletFileCard {
            name,
            action,
            password: Zeroizing::new(String::new()),
        });
        self.focus = Some(Focus::WalletFilePassword);
        self.prompt.clear();
        self.menu_sel = 0;
        self.clear_note();
    }

    /// Drop the wallet-file confirmation card and its typed password.
    pub fn cancel_wallet_file_card(&mut self) {
        self.wallet_file_card = None;
        self.focus = None;
        self.clear_note();
    }

    /// `/request` or `a`: the amount and the address in one card, with
    /// the QR previewed from what has been typed so far. The amount is
    /// prefilled from the current request (or the typed argument), so
    /// reopening to tweak a digit is not retyping.
    pub fn open_request_card(&mut self, amount: Option<&str>) {
        let amount = amount
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.recv_amount
                    .filter(|p| *p > 0)
                    .map(wallet::format_xmr_short)
            })
            .unwrap_or_default();
        // After `set_pane`, which drops the focus and any note: the
        // card is what the keys belong to now.
        self.set_pane(Pane::Receive);
        self.request_card = Some(RequestCard { amount });
        self.focus = Some(Focus::ReqAmount);
    }

    /// Close the card without changing the request on the pane.
    pub fn cancel_request_card(&mut self) {
        self.request_card = None;
        self.focus = None;
        self.clear_note();
    }

    /// `/donate [amount]`: the project's address, a QR of it, and how much
    /// to send. The amount is prefilled from the command, so a decided
    /// tip is one key away from the review; Enter there still signs it.
    pub fn open_donate_card(&mut self, amount: Option<&str>) {
        self.donate_card = Some(DonateCard {
            amount: amount
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_default()
                .to_string(),
        });
        self.focus = Some(Focus::DonateAmount);
        self.prompt.clear();
        self.menu_sel = 0;
        self.clear_note();
    }

    pub fn cancel_donate_card(&mut self) {
        self.donate_card = None;
        self.focus = None;
        self.clear_note();
    }

    /// `a` in the Nodes card: a modal form for a custom host and optional
    /// login, so credentials are not typed into the URL field.
    pub fn open_add_node(&mut self) {
        self.add_node = Some(AddNode::default());
        self.focus = Some(Focus::AddNodeUrl);
        self.prompt.clear();
        self.menu_sel = 0;
        self.clear_note();
    }

    pub fn cancel_add_node(&mut self) {
        self.add_node = None;
        self.focus = None;
        self.clear_note();
    }

    /// `↑↓` in the request card: which address the ask is for. Same list
    /// as the receive pane, so the two surfaces cannot disagree.
    pub fn step_receive(&mut self, delta: i32) {
        let shown = self.receive_shown() as i32 + delta.signum();
        let next = clamp(shown, self.view.known as usize + 1);
        self.receive_index = Some(next as u32);
    }

    /// Open the multi-row form (`/send +`). What was typed into the
    /// single form comes with it — a second payee is the usual reason to
    /// be here, not a reason to retype the first.
    pub fn open_multi_send(&mut self) {
        // A batch pays chosen amounts; it is not a sweep and cannot be
        // one, so asking for rows leaves sweep mode.
        self.sweeping = false;
        self.sweep_below = None;
        self.sweep_tx = None;
        if !self.s_multi {
            let first = SendRow {
                addr: self.s_addr.trim().to_string(),
                amount: self.s_amount.trim().to_string(),
            };
            self.s_multi = true;
            // Whatever was typed, plus a blank row: a batch is opened
            // because there is at least one more payee to add.
            self.s_rows = vec![first, SendRow::default()];
            self.s_row = self.s_rows.len() - 1;
        }
        self.focus = Some(Focus::SAddr);
    }

    /// `^A`. A new row goes under the last one, which is where the next
    /// payee is expected; the cursor follows it.
    pub fn add_send_row(&mut self) {
        self.s_rows.push(SendRow::default());
        self.s_row = self.s_rows.len() - 1;
        self.focus = Some(Focus::SAddr);
    }

    /// `^D`. Never removes the last row: an empty form still needs one
    /// line to type into, and a batch of zero recipients is not a send.
    pub fn del_send_row(&mut self) {
        if self.s_rows.len() <= 1 {
            self.s_rows[0] = SendRow::default();
            self.s_row = 0;
            return;
        }
        self.s_rows.remove(self.s_row);
        self.s_row = self.s_row.min(self.s_rows.len() - 1);
    }

    /// The send source parsed from the form's from field.
    pub fn send_source(&self) -> Result<wallet::SendSource, String> {
        wallet::SendSource::parse(&self.s_from)
    }

    /// Selectable `from` sources on the Send form: aggregate (`all`), `main`,
    /// every known subaddress on account 0, and any other account/minor that
    /// holds funds or carries a label.
    fn send_source_choices(&self) -> Vec<(wallet::SendSource, String, Option<String>, u64, u64)> {
        let v = &self.view;
        let mut addrs: Vec<(u32, u32)> = vec![(0, 0)];
        for m in 1..=v.known {
            addrs.push((0, m));
        }
        for h in &v.holdings {
            if let Some((a, m)) = h.subaddress {
                addrs.push((a, m));
            }
        }
        for o in &v.outputs {
            if let Some((a, m)) = o.subaddress {
                addrs.push((a, m));
            }
        }
        for &(a, m) in v.labels.keys() {
            addrs.push((a, m));
        }
        addrs.sort_unstable();
        addrs.dedup();

        let mut choices = Vec::with_capacity(addrs.len() + 1);
        choices.push((
            wallet::SendSource::Aggregate,
            String::new(),
            None,
            v.unlocked,
            v.balance,
        ));
        for (a, m) in addrs {
            let source = wallet::SendSource::Address(a, m);
            let spec = if a == 0 && m == 0 {
                "main".to_string()
            } else if a == 0 {
                m.to_string()
            } else {
                format!("{a}/{m}")
            };
            let name = v.labels.get(&(a, m)).cloned();
            let spendable = self.source_available(v, source);
            let holding = v
                .holdings
                .iter()
                .find(|h| source.matches_tag(h.subaddress))
                .map(|h| h.amount)
                .unwrap_or(spendable);
            choices.push((source, spec, name, spendable, holding));
        }
        choices
    }

    /// Walk the send form's `from` subaddress list with ↑/↓ or wheel.
    pub fn step_send_source(&mut self, delta: i32) {
        let choices = self.send_source_choices();
        if choices.is_empty() {
            return;
        }
        let cur = self
            .send_source()
            .ok()
            .and_then(|s| choices.iter().position(|(c, _, _, _, _)| *c == s))
            .unwrap_or(0);
        let next = clamp(cur as i32 + delta, choices.len());
        self.s_from = choices[next].1.clone();
        self.send_confirm = None;
        zeroize::Zeroize::zeroize(&mut *self.s_password);
        self.send_prebuilt = None;
    }

    /// Select one `from` choice by index (e.g. from a click on the inline list).
    pub fn select_send_source(&mut self, idx: usize) {
        let choices = self.send_source_choices();
        if let Some((_, spec, _, _, _)) = choices.get(idx) {
            self.focus = Some(Focus::SFrom);
            self.s_from = spec.clone();
            self.send_confirm = None;
            zeroize::Zeroize::zeroize(&mut *self.s_password);
            self.send_prebuilt = None;
        }
    }

    /// Unlocked balance the chosen source can spend. Aggregate uses the
    /// wallet total; an address sums only that address's unlocked coins.
    fn source_available(&self, v: &WalletView, source: wallet::SendSource) -> u64 {
        if source == wallet::SendSource::Aggregate {
            return v.unlocked;
        }
        v.outputs
            .iter()
            .filter(|o| {
                source.matches_tag(o.subaddress)
                    && !o.frozen
                    && o.height + wallet::UNLOCK_WINDOW <= v.tip
            })
            .map(|o| o.amount)
            .sum()
    }

    /// Rows that carry a payment. A blank row at the end is where the
    /// next payee would be typed, so opening the batch form and filling
    /// one row is still a one-payee send; a blank row *between* two
    /// filled ones is not skipped.
    fn send_rows_filled(&self) -> usize {
        let mut n = self.s_rows.len();
        while n > 1
            && self.s_rows[n - 1].addr.trim().is_empty()
            && self.s_rows[n - 1].amount.trim().is_empty()
        {
            n -= 1;
        }
        n
    }

    /// The recipients exactly as typed, in order. This is what the
    /// review quotes, and what a later edit is compared against.
    pub fn send_request(&self) -> Vec<(String, String)> {
        if self.sweeping {
            // The amount is the wallet's, so the row carries none: what
            // the review is compared against is the destination.
            vec![(self.s_addr.trim().to_string(), String::new())]
        } else if self.s_multi {
            self.s_rows[..self.send_rows_filled()]
                .iter()
                .map(|r| (r.addr.trim().to_string(), r.amount.trim().to_string()))
                .collect()
        } else {
            vec![(
                self.s_addr.trim().to_string(),
                self.s_amount.trim().to_string(),
            )]
        }
    }

    /// `esc`: close help, else drop back to the balance pane. Returns false
    /// when there was no inner layer left to unwind. Also the way out of the
    /// node picker on the unlock screen.
    pub fn close(&mut self) -> bool {
        // Dismiss active modals, cards, and pickers in the same top-down
        // precedence order as `handle_key` and `draw`.
        if self.node_opts.is_some() {
            self.close_node_opts();
            return true;
        }
        if self.add_node.is_some() {
            self.cancel_add_node();
            return true;
        }
        // The password card is modal: esc drops what was typed and nothing else.
        if self.pw_change.is_some() {
            self.cancel_password_change();
            return true;
        }
        if self.delete_account_card.is_some() {
            self.cancel_delete_account_card();
            return true;
        }
        if self.wallet_file_card.is_some() {
            self.cancel_wallet_file_card();
            return true;
        }
        // The seed card hides on esc even after the words are up, so the
        // second esc is not what puts them away.
        if self.seed_card.is_some() {
            self.cancel_seed_card();
            return true;
        }
        if self.donate_card.is_some() {
            self.cancel_donate_card();
            return true;
        }
        if self.request_card.is_some() {
            self.cancel_request_card();
            return true;
        }
        if self.contact_add.is_some() {
            self.cancel_contact_add();
            return true;
        }
        if self.contact_picker.is_some() {
            self.cancel_contact_picker();
            return true;
        }
        if self.asset_picker.is_some() {
            self.cancel_asset_picker();
            return true;
        }
        if self.payout_picker.is_some() {
            self.cancel_payout_picker();
            return true;
        }
        if self.fiat_picker.is_some() {
            self.cancel_fiat_picker();
            return true;
        }
        if self.keys_card.is_some() || self.keys_auth.is_some() {
            self.cancel_keys_card();
            return true;
        }
        if self.account_picker.is_some() {
            self.cancel_account_picker();
            return true;
        }
        if self.lang_picker.is_some() {
            self.cancel_lang_picker();
            return true;
        }
        if self.theme_picker.is_some() {
            self.cancel_theme_picker();
            return true;
        }
        if self.fee_picker.is_some() {
            self.cancel_fee_picker();
            return true;
        }
        if self.network_picker.is_some() {
            self.cancel_network_picker();
            return true;
        }
        if self.show_help {
            self.show_help = false;
            return true;
        }
        // Back out one layer at a time: a transaction detail returns to
        // the list it came from, a list narrowed by `/find` shows the
        // whole history again, and only then does esc leave the pane.
        if self.show_tx {
            self.show_tx = false;
            return true;
        }
        if self.hist_filter.is_some() {
            self.hist_filter = None;
            return true;
        }
        // On the lock screen the prompt only ever holds a command, so esc
        // puts a half-typed one down before it dismisses the form behind
        // it.
        if !self.unlocked && !self.prompt.is_empty() {
            self.prompt.clear();
            self.menu_sel = 0;
            return true;
        }
        // A batch is a form, not a pane: esc leaves the form first, so a
        // half-typed batch is not thrown away by the same key that
        // should only put the cursor down.
        if self.s_multi && self.focus.is_some() {
            self.focus = None;
            return true;
        }
        // With a trade up, esc puts the cursor down before it leaves the
        // pane: the deposit card is the subject, and Tab is how the form
        // comes back.
        if self.pane == Pane::Swap && self.swap.trade.is_some() && self.focus.is_some() {
            self.focus = None;
            return true;
        }
        // Already at the balance with nothing open over it: there is no
        // inner layer left, so the caller may back out of the wallet.
        if self.pane == Pane::Balance
            && self.lock_pane.is_none()
            && !self.form_open
            && self.focus.is_none()
            && self.prompt.is_empty()
            && !self.s_multi
        {
            return false;
        }
        self.lock_pane = None;
        self.form_open = false;
        self.show_tx = false;
        self.focus = None;
        self.send_confirm = None;
        self.send_prebuilt = None;
        zeroize::Zeroize::zeroize(&mut *self.s_password);
        self.prompt.clear();
        self.menu_sel = 0;
        self.clear_note();
        self.pane = Pane::Balance;
        true
    }

    /// The fields of whichever surface owns the keyboard. The visible
    /// surface owns Tab: an open pane's fields win even on the unlock
    /// screen, else Tab types into a hidden form.
    pub(crate) fn fields(&self) -> Vec<Focus> {
        // Once the words are up there is nothing left to type, so Tab has
        // no field to walk to.
        if self.delete_account_card.is_some() {
            return vec![Focus::DeleteAccountPassword];
        }
        if self.wallet_file_card.is_some() {
            return vec![Focus::WalletFilePassword];
        }
        if self.seed_card.is_some() {
            return if self.seed_words.is_some() {
                vec![]
            } else {
                vec![Focus::SeedPassword]
            };
        }
        if self.keys_auth.is_some() || self.keys_card.is_some() {
            return if self.keys_card.is_some() {
                vec![]
            } else {
                vec![Focus::KeysPassword]
            };
        }
        if self.pw_change.is_some() {
            return vec![Focus::PwCurrent, Focus::PwNew, Focus::PwConfirm];
        }
        if self.contact_add.is_some() {
            return vec![Focus::ContactName, Focus::ContactAddr];
        }
        if self.add_node.is_some() {
            return vec![Focus::AddNodeUrl, Focus::AddNodeUser, Focus::AddNodePass];
        }
        if let Some(p) = self.lock_pane {
            return match p {
                Pane::Node => vec![Focus::NodeUrl],
                _ => vec![],
            };
        }
        if !self.unlocked {
            if !self.form_open {
                return vec![];
            }
            let mut fields = match self.unlock_mode {
                UnlockMode::Create | UnlockMode::Open => vec![Focus::UName, Focus::UPassword],
                UnlockMode::Restore => vec![Focus::UName, Focus::UPassword, Focus::USeed],
            };
            // A seed offset only exists when the words are being made or
            // read, and only builds with the feature can compute it.
            if passphrase_supported() && self.unlock_mode != UnlockMode::Open {
                fields.push(Focus::UPassphrase);
            }
            if self.unlock_mode == UnlockMode::Restore {
                fields.push(Focus::UHeight);
            }
            // Open has no daemon field: connecting is /connect's job.
            // The picker still stashes its URL into u_daemon, so a
            // /connect before /open auto-connects on unlock.
            if self.unlock_mode != UnlockMode::Open {
                fields.push(Focus::UDaemon);
            }
            return fields;
        }
        match self.pane {
            Pane::Send => {
                if self.send_confirm.is_some() {
                    vec![Focus::SPassword]
                } else {
                    vec![Focus::SAddr, Focus::SAmount, Focus::SFrom]
                }
            }
            // The amount comes last: Enter is how a quote is fetched, so
            // the field Tab lands on at the end has to be the one that
            // submits, not the payout, whose Enter opens a list.
            Pane::Swap => vec![Focus::SwFrom, Focus::SwTo, Focus::SwPayout, Focus::SwAmount],
            Pane::Node => vec![Focus::NodeUrl],
            _ => vec![],
        }
    }

    pub fn cycle_focus(&mut self) {
        self.cycle_focus_by(1);
    }

    pub fn cycle_focus_back(&mut self) {
        self.cycle_focus_by(-1);
    }

    fn cycle_focus_by(&mut self, dir: i32) {
        let list = self.fields();
        if list.is_empty() {
            return;
        }
        self.focus = Some(match self.focus {
            Some(f) => {
                let i = list.iter().position(|&x| x == f).unwrap_or(0) as i32;
                list[((i + dir).rem_euclid(list.len() as i32)) as usize]
            }
            // Tab enters the form where the typing actually happens:
            // restoring means pasting a seed, and the name already has a
            // usable default.
            None => {
                if !self.unlocked && self.unlock_mode == UnlockMode::Restore {
                    Focus::USeed
                } else {
                    list[0]
                }
            }
        });
    }

    pub fn type_char(&mut self, c: char) {
        if let Some(f) = self.focus {
            if let Some(b) = self.buf_mut(f) {
                b.push(c);
            }
        }
    }

    /// Whether the focused field has nothing typed yet. Used to tell a
    /// `/` that starts a command from one that is a character inside a
    /// password, subaddress spec (`0/1`), or URL: an empty field has no
    /// character to lose.
    pub fn field_empty(&self) -> bool {
        let row = self.s_row.min(self.s_rows.len().saturating_sub(1));
        match self.focus {
            None => true,
            Some(Focus::UName) => self.u_name.is_empty(),
            Some(Focus::UPassword) => self.u_password.is_empty(),
            Some(Focus::UPassphrase) => self.u_passphrase.is_empty(),
            Some(Focus::USeed) => self.u_seed.is_empty(),
            Some(Focus::UHeight) => self.u_height.is_empty(),
            Some(Focus::UDaemon) => self.u_daemon.is_empty(),
            Some(Focus::SAddr) if self.s_multi => {
                self.s_rows.get(row).is_some_and(|r| r.addr.is_empty())
            }
            Some(Focus::SAmount) if self.s_multi => {
                self.s_rows.get(row).is_some_and(|r| r.amount.is_empty())
            }
            Some(Focus::SAddr) => self.s_addr.is_empty(),
            Some(Focus::SAmount) => self.s_amount.is_empty(),
            Some(Focus::SFrom) => self.s_from.is_empty(),
            Some(Focus::SwFrom) => self.swap.from.is_empty(),
            Some(Focus::SwTo) => self.swap.to.is_empty(),
            Some(Focus::SwAmount) => self.swap.amount.is_empty(),
            Some(Focus::SwPayout) => self.swap.payout_addr.is_empty(),
            Some(Focus::NodeUrl) => self.node_url.is_empty(),
            Some(Focus::ContactName) => self.contact_add.as_ref().is_none_or(|c| c.name.is_empty()),
            Some(Focus::ContactAddr) => self.contact_add.as_ref().is_none_or(|c| c.addr.is_empty()),
            Some(Focus::AddNodeUrl) => self.add_node.as_ref().is_none_or(|c| c.url.is_empty()),
            Some(Focus::AddNodeUser) => self.add_node.as_ref().is_none_or(|c| c.user.is_empty()),
            Some(Focus::AddNodePass) => {
                self.add_node.as_ref().is_none_or(|c| c.password.is_empty())
            }
            Some(_) => false,
        }
    }

    /// Insert a whole paste as one edit. Whitespace runs collapse to a
    /// single space: a seed copied out of a chat window wraps, and a
    /// trailing newline would otherwise read as Enter and submit.
    pub fn insert_text(&mut self, text: &str) {
        // The backup gate owns the keyboard; a stray paste must not type
        // into a form the user cannot see. The same goes for a revealed
        // seed, whose card has no field left to type into.
        if self.pending_backup.is_some()
            || (self.seed_card.is_some() && self.focus.is_none())
            || self.keys_card.is_some()
        {
            return;
        }
        // A clipboard can hold megabytes; a field only ever needs a line.
        // One allocation: capped + whitespace-collapsed in a single pass
        // (the old code built a capped `String`, then a `Vec<&str>`, then
        // the joined result).
        let capped_len = text
            .char_indices()
            .nth(PASTE_MAX)
            .map(|(i, _)| i)
            .unwrap_or(text.len());
        let capped = &text[..capped_len];
        let mut flat = String::with_capacity(capped.len());
        for (i, word) in capped.split_whitespace().enumerate() {
            if i > 0 {
                flat.push(' ');
            }
            flat.push_str(word);
        }
        if flat.is_empty() {
            return;
        }
        match self.focus {
            Some(f) => {
                if let Some(b) = self.buf_mut(f) {
                    b.push_str(&flat);
                }
            }
            None => {
                self.prompt.push_str(&flat);
                self.menu_sel = 0;
            }
        }
    }

    pub fn backspace(&mut self) {
        if let Some(f) = self.focus {
            if let Some(b) = self.buf_mut(f) {
                b.pop();
            }
        }
    }

    fn buf_mut(&mut self, f: Focus) -> Option<&mut String> {
        // The password card only exists while it is open; a stale focus
        // that outlived it must type nowhere rather than panic.
        match f {
            Focus::PwCurrent => return self.pw_change.as_mut().map(|p| &mut *p.current),
            Focus::PwNew => return self.pw_change.as_mut().map(|p| &mut *p.new),
            Focus::PwConfirm => return self.pw_change.as_mut().map(|p| &mut *p.confirm),
            Focus::SeedPassword => return self.seed_card.as_mut().map(|c| &mut *c.password),
            Focus::KeysPassword => return self.keys_auth.as_mut().map(|c| &mut *c.password),
            Focus::DeleteAccountPassword => {
                return self.delete_account_card.as_mut().map(|c| &mut *c.password);
            }
            Focus::WalletFilePassword => {
                return self.wallet_file_card.as_mut().map(|c| &mut *c.password);
            }
            Focus::ReqAmount => return self.request_card.as_mut().map(|r| &mut r.amount),
            Focus::DonateAmount => return self.donate_card.as_mut().map(|d| &mut d.amount),
            Focus::AddNodeUrl => return self.add_node.as_mut().map(|c| &mut c.url),
            Focus::AddNodeUser => return self.add_node.as_mut().map(|c| &mut c.user),
            Focus::AddNodePass => return self.add_node.as_mut().map(|c| &mut *c.password),
            Focus::ContactName => return self.contact_add.as_mut().map(|c| &mut c.name),
            Focus::ContactAddr => return self.contact_add.as_mut().map(|c| &mut c.addr),
            _ => {}
        }
        // In the batch form the two send fields belong to the selected
        // row, so typing, paste and backspace need no separate path.
        let row = self.s_row.min(self.s_rows.len().saturating_sub(1));
        Some(match f {
            Focus::UName => &mut self.u_name,
            Focus::UPassword => &mut *self.u_password,
            Focus::UPassphrase => &mut *self.u_passphrase,
            Focus::USeed => &mut *self.u_seed,
            Focus::UHeight => &mut self.u_height,
            Focus::UDaemon => &mut self.u_daemon,
            Focus::SAddr if self.s_multi => &mut self.s_rows[row].addr,
            Focus::SAmount if self.s_multi => &mut self.s_rows[row].amount,
            Focus::SAddr => &mut self.s_addr,
            Focus::SAmount => &mut self.s_amount,
            Focus::SFrom => &mut self.s_from,
            Focus::SPassword => &mut *self.s_password,
            Focus::SwFrom => &mut self.swap.from,
            Focus::SwTo => &mut self.swap.to,
            Focus::SwAmount => &mut self.swap.amount,
            Focus::SwPayout => &mut self.swap.payout_addr,
            Focus::NodeUrl => &mut self.node_url,
            // Handled by the early returns above; kept exhaustive so a
            // new focus cannot silently type into the wrong buffer.
            Focus::PwCurrent
            | Focus::PwNew
            | Focus::PwConfirm
            | Focus::SeedPassword
            | Focus::KeysPassword
            | Focus::DeleteAccountPassword
            | Focus::WalletFilePassword
            | Focus::ReqAmount
            | Focus::DonateAmount
            | Focus::AddNodeUrl
            | Focus::AddNodeUser
            | Focus::AddNodePass
            | Focus::ContactName
            | Focus::ContactAddr => return None,
        })
    }

    /// `↑↓` / page. The palette owns the arrows while it is open,
    /// otherwise they move the current pane's selection.
    pub fn nav(&mut self, delta: i32) {
        if self.network_picker.is_some() {
            self.network_picker_move(delta);
            return;
        }
        if self.fee_picker.is_some() {
            self.fee_picker_move(delta);
            return;
        }
        if self.theme_picker.is_some() {
            self.theme_picker_move(delta);
            return;
        }
        if self.menu_open() {
            self.menu_move(delta);
            return;
        }
        match self.lock_pane {
            Some(Pane::Node) => {
                // The filtered curated remotes, plus the local row when
                // it belongs to what is shown.
                let n = self.node_rows().len() + usize::from(self.local_row_shown());
                self.node_sel = clamp(self.node_sel as i32 + delta, n);
            }
            _ if !self.unlocked => {
                // The /open picker owns the arrows while its form is up;
                // with no form, the welcome list is what they walk.
                if self.form_open {
                    if self.unlock_mode == UnlockMode::Open {
                        self.select_wallet(delta);
                    }
                } else {
                    self.wallet_sel =
                        clamp(self.wallet_sel as i32 + delta, self.wallet_files.len());
                }
            }
            _ => match self.pane {
                Pane::Balance => {
                    let n = self.view.history.len();
                    self.hist_sel = clamp(self.hist_sel as i32 + delta, n);
                }
                Pane::Debug => {
                    // Up sees older lines. delta is negative for Up.
                    if delta < 0 {
                        self.log_scroll =
                            (self.log_scroll + delta.unsigned_abs() as usize).min(self.log.len());
                    } else {
                        self.log_scroll = self.log_scroll.saturating_sub(delta as usize);
                    }
                }
                // On the send `from` field, up/down walks the wallet's
                // subaddresses (all, main, sub 1, …) so the user never has to
                // memorise indices. Checked ahead of `s_multi` so batch sends
                // can pick a source the same way.
                Pane::Send if self.focus == Some(Focus::SFrom) => {
                    self.step_send_source(delta);
                }
                // A batch is edited row by row, so up/down walk the rows
                // instead of leaving the pane.
                Pane::Send if self.s_multi && self.focus.is_some() => {
                    self.s_row = clamp(self.s_row as i32 + delta, self.s_rows.len());
                }
                // On a sell or buy field the arrows walk the chains that
                // ticker is offered on, which is the difference between
                // usdt on tron and usdt on eth.
                Pane::Swap if matches!(self.focus, Some(Focus::SwFrom) | Some(Focus::SwTo)) => {
                    self.step_net(self.focus == Some(Focus::SwFrom), delta);
                }
                // With the payout field focused, the arrows walk the
                // wallet's own addresses instead of the quote list: main,
                // then every subaddress that exists. It is the receive
                // pane's selection, so the two surfaces cannot disagree
                // about which address "receive to" means.
                Pane::Swap
                    if self.focus == Some(Focus::SwPayout)
                        && self.swap.to.eq_ignore_ascii_case("xmr") =>
                {
                    let shown = self.receive_shown() as i32 + delta;
                    let next = clamp(shown, self.view.known as usize + 1);
                    self.receive_index = Some(next as u32);
                    // An address typed here is a different choice; walking
                    // back to one of ours replaces it rather than editing
                    // it a character at a time.
                    self.swap.payout_addr.clear();
                }
                Pane::Swap => {
                    let n = self
                        .swap
                        .rate
                        .as_ref()
                        .map(|r| r.quotes.len().min(6))
                        .unwrap_or(0);
                    self.quote_sel = clamp(self.quote_sel as i32 + delta, n);
                }
                // Same list as the locked picker. Without this arm, `/connect`
                // after `/open` draws the rows but ↑↓ never move the highlight,
                // so Enter can only dial the first row (localhost).
                Pane::Node => {
                    let n = self.node_rows().len() + usize::from(self.local_row_shown());
                    self.node_sel = clamp(self.node_sel as i32 + delta, n);
                }
                Pane::Outputs => {
                    let n = self.view.outputs.len();
                    self.out_sel = clamp(self.out_sel as i32 + delta, n);
                }
                // Main plus every address handed out: up is older, down is
                // newer, and there is nothing past the newest — an address
                // nobody has been given is not worth walking to.
                // PgUp/PgDn/Home/End scroll the holdings by what is on
                // screen; the arrows stay on the address.
                Pane::Receive if delta.unsigned_abs() > 1 => {
                    let step = if delta.abs() > PAGE {
                        delta as isize
                    } else {
                        delta.signum() as isize * self.hold_rows.get() as isize
                    };
                    self.hold_scroll
                        .set(self.hold_scroll.get().saturating_add_signed(step));
                }
                Pane::Receive => self.step_receive(delta),
                _ => {}
            },
        }
    }

    pub fn page(&mut self, dir: i32) {
        self.nav(dir * PAGE);
    }

    pub fn selected_tx(&self) -> Option<&HistoryRow> {
        self.view.history.get(self.hist_sel)
    }

    /// The key images picked on `/outputs`, in a stable order. Zero means
    /// automatic selection, which is what most sends use.
    pub fn picked_key_images(&self) -> Vec<[u8; 32]> {
        let mut picked: Vec<[u8; 32]> = self
            .view
            .outputs
            .iter()
            .filter(|o| self.out_picked.contains(&o.key_image))
            .map(|o| o.key_image)
            .collect();
        picked.sort_unstable();
        picked
    }

    // -- receiving -------------------------------------------------------

    /// Which address the receive pane is on: 0 is the main address, and
    /// `None` follows the newest one that exists.
    pub fn receive_shown(&self) -> u32 {
        self.receive_index
            .unwrap_or(self.view.known)
            .min(self.view.known)
    }

    /// Point the shown receive address at the cached one for the current
    /// selection. Runs even while the wallet lock is busy, so the address
    /// follows the label the moment ↑↓ or `/receive` moves it.
    pub fn sync_receive_address(&mut self) {
        let shown = self.receive_shown() as usize;
        if let Some(addr) = self.view.receive_addresses.get(shown) {
            self.view.receive_address.clone_from(addr);
        }
    }

    /// The address on screen — which is also what `c` copies. Before a
    /// wallet loads there is neither, and the caller gets an empty string
    /// rather than the main address of a wallet that isn't open.
    pub fn shown_address(&self) -> String {
        if self.view.receive_address.is_empty() {
            self.view.address.clone()
        } else {
            self.view.receive_address.clone()
        }
    }

    /// The payment link for the address on screen when an amount was
    /// asked for, which is what the QR encodes and `c` copies: the bare
    /// address when there is no amount, and nothing before a wallet loads
    /// so an empty surface never yields a URL to nowhere.
    pub fn receive_request(&self) -> Option<String> {
        let addr = self.shown_address();
        if addr.is_empty() {
            return None;
        }
        Some(wallet::payment_uri(&addr, self.recv_amount))
    }

    /// The same `main` / `sub 3` label the activity list uses, so a
    /// payment can be matched to the address that holds it.
    pub fn receive_label(&self) -> String {
        let index = Some((0, self.receive_shown()));
        wallet::sub_label_named(
            index,
            index
                .and_then(|i| self.view.labels.get(&i))
                .map(String::as_str),
        )
    }

    /// `^A` on the swap pane: the `receive to` field shows either the
    /// name this wallet keeps for the address or the address itself. A
    /// name is easier to check against what was intended; the address is
    /// what a receipt has to match. Display only — the payout submitted
    /// is the same address either way.
    pub fn toggle_payout_addr(&mut self) -> String {
        self.swap.show_payout_addr = !self.swap.show_payout_addr;
        if self.swap.show_payout_addr {
            "receive to shows the address — ^a for the label".to_string()
        } else {
            format!(
                "receive to shows {} — ^a for the address",
                self.receive_label()
            )
        }
    }

    /// `/stealth`, `s`: the screen stops naming money. Copying still copies
    /// the real address and sending still sends the real amount — this
    /// changes the picture, never the wallet.
    pub fn toggle_stealth(&mut self) -> String {
        self.stealth = !self.stealth;
        if self.stealth {
            "stealth on — amounts, balances and addresses hidden".to_string()
        } else {
            "stealth off — the wallet is on screen again".to_string()
        }
    }

    /// One amount, as the screen may show it.
    fn xmr(&self, pico: u64) -> String {
        if self.stealth {
            HIDDEN.to_string()
        } else {
            format_xmr_short(pico)
        }
    }

    /// One address, as the screen may show it. The send form keeps its
    /// buffer: a mask over a field being edited would hide the address
    /// the person is about to pay.
    fn addr<'a>(&self, addr: &'a str) -> Cow<'a, str> {
        if self.stealth {
            Cow::Borrowed(HIDDEN)
        } else {
            Cow::Borrowed(addr)
        }
    }

    // -- ordering --------------------------------------------------------

    /// Put a freshly built activity list in the chosen order.
    ///
    /// `refresh_view` rebuilds the list from the wallet every frame, so
    /// the order is applied here rather than stored. The highlight is
    /// pinned to the selected transaction's hash across the reorder: the
    /// list should move under the cursor, not the cursor move to another
    /// payment because the rows moved around it.
    pub fn order_history(&mut self, rows: &mut [HistoryRow]) {
        let keep = self
            .view
            .history
            .get(self.hist_sel)
            .map(|h| h.tx_hash.clone());
        // A pending send is the newest thing that happened, even though
        // it has no time yet: putting it at the bottom of a newest-first
        // list is how a payment someone just made looks missing.
        let at = |r: &HistoryRow| if r.pending() { u64::MAX } else { r.time };
        match self.hist_sort {
            HistSort::Date => rows.sort_by(|a, b| {
                at(b)
                    .cmp(&at(a))
                    .then(b.height.cmp(&a.height))
                    .then(a.tx_hash.cmp(&b.tx_hash))
            }),
            HistSort::Amount => rows.sort_by(|a, b| {
                b.amount
                    .cmp(&a.amount)
                    .then(b.time.cmp(&a.time))
                    .then(a.tx_hash.cmp(&b.tx_hash))
            }),
            // Worth per row uses its own block-time rate, so it is not
            // the amount order any more: rows with no price sort last.
            HistSort::Fiat => rows.sort_by(|a, b| {
                let key = |r: &HistoryRow| r.fiat_value;
                match (key(a), key(b)) {
                    (Some(x), Some(y)) => y.partial_cmp(&x).unwrap_or(std::cmp::Ordering::Equal),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }
                .then(b.amount.cmp(&a.amount))
                .then(b.time.cmp(&a.time))
                .then(a.tx_hash.cmp(&b.tx_hash))
            }),
            HistSort::Address => rows.sort_by(|a, b| {
                a.sub_label()
                    .cmp(&b.sub_label())
                    .then(b.time.cmp(&a.time))
                    .then(a.tx_hash.cmp(&b.tx_hash))
            }),
            HistSort::Direction => rows.sort_by(|a, b| {
                b.kind
                    .cmp(&a.kind)
                    .then(b.time.cmp(&a.time))
                    .then(a.tx_hash.cmp(&b.tx_hash))
            }),
        }
        if !self.hist_desc {
            rows.reverse();
        }
        if let Some(hash) = keep {
            if let Some(i) = rows.iter().position(|r| r.tx_hash == hash) {
                self.hist_sel = i;
            }
        }
        self.hist_sel = self.hist_sel.min(rows.len().saturating_sub(1));
    }

    /// Take the wallet's rows as the activity list, applying `/find`.
    ///
    /// A filter narrows the view, not the wallet, so the unfiltered count
    /// is kept for the card's `N of M`. The selection follows the
    /// transaction, not the row number: a filter that leaves the selected
    /// row visible must not jump to whichever row now sits at that index.
    /// When the row is gone the detail view has nothing left to describe,
    /// so it closes rather than describing an invisible row.
    pub fn set_history(&mut self, rows: Vec<HistoryRow>) {
        self.view.history_total = rows.len();
        let query = self.hist_filter.clone().unwrap_or_default();
        if query.trim().is_empty() {
            self.view.history = rows;
            self.hist_sel = self.hist_sel.min(self.view.history.len().saturating_sub(1));
            return;
        }
        let keep = rows.get(self.hist_sel).map(|h| h.tx_hash.clone());
        let kept: Vec<HistoryRow> = rows
            .into_iter()
            .filter(|h| history_matches(h, &query))
            .collect();
        self.hist_sel = match keep {
            Some(hash) => match kept.iter().position(|r| r.tx_hash == hash) {
                Some(i) => i,
                None => {
                    self.show_tx = false;
                    0
                }
            },
            None => 0,
        };
        self.hist_sel = self.hist_sel.min(kept.len().saturating_sub(1));
        if kept.is_empty() {
            self.show_tx = false;
        }
        self.view.history = kept;
    }

    /// Click on a column header: order by that column, and clicking the
    /// column already in use flips the direction.
    pub fn sort_by(&mut self, key: HistSort) {
        if self.hist_sort == key {
            self.hist_desc = !self.hist_desc;
        } else {
            self.hist_sort = key;
            self.hist_desc = true;
        }
    }

    /// `/sort` with no column steps to the next one; a named direction
    /// changes only the direction.
    pub fn sort_cmd(&mut self, key: Option<HistSort>, desc: Option<bool>) -> String {
        match key {
            Some(k) => {
                self.hist_sort = k;
                if desc.is_none() {
                    self.hist_desc = true;
                }
            }
            None if desc.is_none() => self.hist_sort = self.hist_sort.next(),
            None => {}
        }
        if let Some(d) = desc {
            self.hist_desc = d;
        }
        format!(
            "activity order: {} {}",
            self.hist_sort.label(),
            if self.hist_desc { "↓" } else { "↑" }
        )
    }

    // -- pointer ---------------------------------------------------------

    /// Record a clickable rect for this frame.
    fn hit(&self, rect: Rect, hit: Hit) {
        self.hits.borrow_mut().push((rect, hit));
    }

    /// What the pointer is over. Later hits win: a modal is drawn after
    /// the pane underneath it, so the topmost thing under the cursor is
    /// the one that answers.
    pub fn hit_at(&self, col: u16, row: u16) -> Option<Hit> {
        let at = Position::new(col, row);
        self.hits
            .borrow()
            .iter()
            .rev()
            .find(|(r, _)| r.contains(at))
            .map(|(_, h)| *h)
    }

    /// Resolve a left click at `(col, row)`.
    ///
    /// Everything that only moves the app's own state happens here;
    /// anything that needs the event loop (running a command, dialling a
    /// node, saving a theme) is returned as an intent. Both input paths
    /// end in the same state changes, so a click cannot do something the
    /// keyboard cannot.
    pub fn click(&mut self, col: u16, row: u16) -> Option<Click> {
        match self.hit_at(col, row)? {
            Hit::Menu(i) => {
                self.menu_sel = i;
                Some(Click::Menu)
            }
            Hit::Theme(i) => Some(Click::Theme(i)),
            Hit::Lang(i) => Some(Click::Lang(i)),
            Hit::Fee(i) => Some(Click::Fee(i)),
            Hit::Network(i) => Some(Click::Network(i)),
            Hit::Account(i) => Some(Click::Account(i)),
            Hit::Fiat(i) => {
                self.fiat_picker_goto(i);
                Some(Click::Fiat(i))
            }
            Hit::FiatSort => Some(Click::FiatSort),
            Hit::FiatPin => Some(Click::FiatPin),
            Hit::FiatStar(i) => {
                // The star pins the row under the pointer, not whichever
                // row was highlighted before the click.
                self.fiat_picker_goto(i);
                Some(Click::FiatPin)
            }
            Hit::NodeList => Some(Click::NodeList),
            Hit::Node(i) => {
                self.node_sel = i;
                Some(Click::Node)
            }
            Hit::Tab(p) => {
                self.set_pane(p);
                None
            }
            Hit::Asset(i) => {
                self.asset_picker_goto(i);
                Some(Click::Asset)
            }
            Hit::Payout(i) => {
                self.payout_picker_goto(i);
                Some(Click::Payout)
            }
            Hit::SendSource(i) => {
                self.select_send_source(i);
                None
            }
            Hit::HistorySort(key) => {
                self.sort_by(key);
                None
            }
            Hit::HistoryRow(i) => {
                // First click moves the highlight; clicking the row that
                // is already highlighted opens it, the way Enter does. A
                // stray click then cannot hide the list.
                let again = self.hist_sel == i && !self.show_tx && self.prompt.trim().is_empty();
                self.hist_sel = i;
                if again && !self.view.history.is_empty() {
                    self.show_tx = true;
                }
                None
            }
        }
    }

    /// Wheel over the open `/` palette scrolls its commands; otherwise
    /// over the dashboard it walks the activity list, over the debug
    /// console it walks the log, and over receive it walks subaddresses.
    pub fn wheel(&mut self, up: bool) {
        if self.menu_open() {
            self.menu_move(if up { -1 } else { 1 });
            return;
        }
        match self.pane {
            Pane::Balance if self.unlocked && !self.show_tx => {
                let n = self.view.history.len();
                let d = if up { -1 } else { 1 };
                self.hist_sel = clamp(self.hist_sel as i32 + d, n);
            }
            Pane::Debug => {
                if up {
                    self.log_scroll = (self.log_scroll + 1).min(self.log.len());
                } else {
                    self.log_scroll = self.log_scroll.saturating_sub(1);
                }
            }
            // Same walk as the arrows on the receive pane, so a wheel over
            // the address reaches the older ones too.
            Pane::Receive => {
                let shown = self.receive_shown() as i32 + if up { -1 } else { 1 };
                let next = clamp(shown, self.view.known as usize + 1);
                self.receive_index = Some(next as u32);
            }
            Pane::Send if self.focus == Some(Focus::SFrom) => {
                self.step_send_source(if up { -1 } else { 1 });
            }
            _ => {}
        }
    }

    /// Click on a theme row: preview it, the same as walking to it.
    pub fn theme_picker_goto(&mut self, i: usize) {
        let Some(mut picker) = self.theme_picker.take() else {
            return;
        };
        picker.sel = i.min(theme::count().saturating_sub(1));
        theme::select(picker.sel);
        self.theme_picker = Some(picker);
    }

    /// Reload the /open picker. Keeps the current name when it still
    /// names a file, otherwise the highlight — and the name field with
    /// it — lands on the first file.
    pub fn refresh_wallets(&mut self) {
        self.wallet_files = wallet::list_wallets();
        self.wallet_sel = self
            .wallet_files
            .iter()
            .position(|n| *n == self.u_name)
            .unwrap_or(0);
        self.sync_wallet_name();
    }

    /// The name in a create or restore form already belongs to a file.
    /// Asked as the name field is left, not at submit: a wallet file holds
    /// someone's keys, so the name is settled before a password and a seed
    /// are typed into a form that cannot go through.
    pub fn unlock_name_taken(&self) -> bool {
        matches!(self.unlock_mode, UnlockMode::Create | UnlockMode::Restore)
            && self.form_open
            && self.wallet_files.iter().any(|n| *n == self.u_name.trim())
    }

    /// Enter on the welcome list: unlock the highlighted wallet. The name
    /// field is filled rather than skipped, because the password form is
    /// the one place an unlock starts — and the only thing left to type is
    /// the password. Returns false when there is nothing to open.
    pub fn pick_wallet(&mut self) -> bool {
        let Some(name) = self
            .wallet_files
            .get(
                self.wallet_sel
                    .min(self.wallet_files.len().saturating_sub(1)),
            )
            .cloned()
        else {
            return false;
        };
        self.u_name = name;
        zeroize::Zeroize::zeroize(&mut *self.u_password);
        self.unlock_mode = UnlockMode::Open;
        self.form_open = true;
        self.focus = Some(Focus::UPassword);
        true
    }

    /// Move the /open highlight and keep the name field on it, so what
    /// Enter submits is always what the highlight shows.
    pub fn select_wallet(&mut self, delta: i32) {
        self.wallet_sel = clamp(self.wallet_sel as i32 + delta, self.wallet_files.len());
        self.sync_wallet_name();
    }

    fn sync_wallet_name(&mut self) {
        if self.unlock_mode == UnlockMode::Open {
            if let Some(name) = self.wallet_files.get(self.wallet_sel) {
                self.u_name = name.clone();
            }
        }
    }

    // -- palette ---------------------------------------------------------

    pub fn menu_open(&self) -> bool {
        self.naming.is_none() && self.out_naming.is_none() && self.prompt.starts_with('/')
    }

    // -- naming ----------------------------------------------------------

    /// `r` on the receive pane: edit the label in place, prefilled so it
    /// can be corrected rather than retyped. The text is the prompt
    /// buffer, but no command is parsed while `naming` is set.
    pub fn begin_name(&mut self, index: u32, current: Option<&str>) {
        self.naming = Some(index);
        self.prompt = current.unwrap_or("").to_string();
        self.focus = None;
        self.menu_sel = 0;
    }

    /// esc: the wallet never saw the text, so nothing has to be undone.
    pub fn cancel_name(&mut self) {
        self.naming = None;
        self.prompt.clear();
        self.menu_sel = 0;
    }

    /// Enter: hand back the subaddress and what was typed. Empty text is
    /// the clear, the same as a bare `/name`.
    pub fn take_name(&mut self) -> Option<(u32, String)> {
        let index = self.naming.take()?;
        let text = std::mem::take(&mut self.prompt);
        self.menu_sel = 0;
        Some((index, text))
    }

    /// `r` on `/outputs`: edit the coin's name in place, prefilled so a
    /// typo is corrected rather than retyped. Same buffer discipline as
    /// the subaddress label: Enter is the save, esc throws the text away.
    pub fn begin_output_name(&mut self, key_image: [u8; 32], current: Option<&str>) {
        self.out_naming = Some(key_image);
        self.prompt = current.unwrap_or("").to_string();
        self.focus = None;
        self.menu_sel = 0;
    }

    pub fn cancel_output_name(&mut self) {
        self.out_naming = None;
        self.prompt.clear();
        self.menu_sel = 0;
    }

    pub fn take_output_name(&mut self) -> Option<([u8; 32], String)> {
        let key_image = self.out_naming.take()?;
        let text = std::mem::take(&mut self.prompt);
        self.menu_sel = 0;
        Some((key_image, text))
    }

    pub fn menu_matches(&self) -> Vec<&cmd::MenuItem> {
        let q = self.prompt.strip_prefix('/').unwrap_or("").trim();
        cmd::filter_menu(q, self.unlocked)
    }

    pub fn menu_move(&mut self, delta: i32) {
        let n = self.menu_matches().len();
        if n == 0 {
            self.menu_sel = 0;
            return;
        }
        if delta.abs() == 1 {
            self.menu_sel = (self.menu_sel as i32 + delta).rem_euclid(n as i32) as usize;
        } else {
            self.menu_sel = clamp(self.menu_sel as i32 + delta, n);
        }
    }

    // -- themes ----------------------------------------------------------

    /// Open `/themes` on the palette in use: the first frame of the picker
    /// is the app as it already looks, so no highlight lies about what is
    /// applied.
    pub fn open_account_picker(&mut self, rows: Vec<AccountRow>, active: u32) {
        let sel = rows.iter().position(|r| r.index == active).unwrap_or(0);
        self.account_picker = Some(AccountPicker { sel, rows });
    }

    pub fn account_picker_move(&mut self, delta: i32) {
        let Some(p) = self.account_picker.as_mut() else {
            return;
        };
        // Last row is "+ new account".
        let total = p.rows.len() + 1;
        p.sel = (p.sel as i32 + delta).clamp(0, total.saturating_sub(1) as i32) as usize;
    }

    pub fn account_picker_goto(&mut self, idx: usize) {
        let Some(p) = self.account_picker.as_mut() else {
            return;
        };
        if idx <= p.rows.len() {
            p.sel = idx;
        }
    }

    /// Returns `Some(Some(index))` to switch to an existing account, or
    /// `Some(None)` to create a new account.
    pub fn take_account_picker(&mut self) -> Option<Option<u32>> {
        let p = self.account_picker.take()?;
        Some(p.rows.get(p.sel).map(|r| r.index))
    }

    pub fn selected_account_picker(&self) -> Option<u32> {
        let p = self.account_picker.as_ref()?;
        p.rows.get(p.sel).map(|r| r.index)
    }

    pub fn cancel_account_picker(&mut self) {
        self.account_picker = None;
    }

    pub fn open_lang_picker(&mut self) {
        let cur = crate::i18n::current() as usize;
        self.lang_picker = Some(LangPicker {
            sel: cur,
            original: cur,
        });
    }

    pub fn lang_picker_move(&mut self, delta: i32) {
        let Some(p) = self.lang_picker.as_mut() else {
            return;
        };
        let n = crate::i18n::ALL.len();
        p.sel = (p.sel as i32 + delta).clamp(0, n.saturating_sub(1) as i32) as usize;
        crate::i18n::set(crate::i18n::ALL[p.sel]);
    }

    pub fn lang_picker_goto(&mut self, idx: usize) {
        let Some(p) = self.lang_picker.as_mut() else {
            return;
        };
        if idx < crate::i18n::ALL.len() {
            p.sel = idx;
            crate::i18n::set(crate::i18n::ALL[p.sel]);
        }
    }

    pub fn take_lang_picker(&mut self) -> Option<crate::i18n::Lang> {
        let p = self.lang_picker.take()?;
        let lang = crate::i18n::ALL
            .get(p.sel)
            .copied()
            .unwrap_or(crate::i18n::Lang::En);
        crate::i18n::set(lang);
        Some(lang)
    }

    pub fn cancel_lang_picker(&mut self) {
        if let Some(p) = self.lang_picker.take() {
            let orig = crate::i18n::ALL
                .get(p.original)
                .copied()
                .unwrap_or(crate::i18n::Lang::En);
            crate::i18n::set(orig);
        }
    }

    pub fn open_theme_picker(&mut self) {
        let i = theme::current();
        self.theme_picker = Some(ThemePicker { sel: i, origin: i });
        // The picker owns the keyboard now; leaving `/themes` in the
        // prompt would make the next Enter run the command again.
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    /// Walk the list with the whole app as the preview.
    pub fn theme_picker_move(&mut self, delta: i32) {
        let Some(mut picker) = self.theme_picker.take() else {
            return;
        };
        let n = theme::count().max(1) as i32;
        picker.sel = (picker.sel as i32 + delta).rem_euclid(n) as usize;
        theme::select(picker.sel);
        self.theme_picker = Some(picker);
    }

    /// `esc`: the palettes walked past on the way are not the user's
    /// choice, so put back the one that was running.
    pub fn cancel_theme_picker(&mut self) {
        if let Some(picker) = self.theme_picker.take() {
            theme::select(picker.origin);
        }
    }

    /// Close the picker and return the palette to keep.
    pub fn take_theme_picker(&mut self) -> Option<&'static str> {
        let picker = self.theme_picker.take()?;
        theme::at(picker.sel).map(|p| p.name)
    }

    // -- fee priority ----------------------------------------------------

    /// Open `/fee` on the priority in force: walking the list previews it
    /// on the send pane, Enter keeps it and esc puts the old one back.
    pub fn open_fee_picker(&mut self) {
        let cur = wallet::FeeLevel::ALL
            .iter()
            .position(|l| *l == self.fee_level)
            .unwrap_or(1);
        self.fee_picker = Some(FeePicker {
            sel: cur,
            origin: cur,
        });
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    pub fn fee_picker_move(&mut self, delta: i32) {
        let Some(p) = self.fee_picker.as_mut() else {
            return;
        };
        let n = wallet::FeeLevel::ALL.len();
        p.sel = (p.sel as i32 + delta).clamp(0, n.saturating_sub(1) as i32) as usize;
        let idx = p.sel;
        self.fee_level = wallet::FeeLevel::ALL[idx];
    }

    pub fn fee_picker_goto(&mut self, idx: usize) {
        let Some(p) = self.fee_picker.as_mut() else {
            return;
        };
        if idx < wallet::FeeLevel::ALL.len() {
            p.sel = idx;
            self.fee_level = wallet::FeeLevel::ALL[idx];
        }
    }

    /// Close the picker and return the priority to keep.
    pub fn take_fee_picker(&mut self) -> Option<wallet::FeeLevel> {
        let p = self.fee_picker.take()?;
        let level = wallet::FeeLevel::ALL
            .get(p.sel)
            .copied()
            .unwrap_or_default();
        self.fee_level = level;
        Some(level)
    }

    /// `esc`: a priority walked past on the way is not the user's choice,
    /// so put the one that was running back.
    pub fn cancel_fee_picker(&mut self) {
        if let Some(p) = self.fee_picker.take() {
            self.fee_level = wallet::FeeLevel::ALL
                .get(p.origin)
                .copied()
                .unwrap_or_default();
        }
    }

    // -- network ---------------------------------------------------------

    /// Open `/network` on the network in force: walking previews the
    /// choice, Enter keeps it and esc puts the old network back.
    pub fn open_network_picker(&mut self) {
        let cur = self.network_idx.min(2);
        self.network_picker = Some(NetworkPicker {
            sel: cur,
            origin: cur,
        });
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    pub fn network_picker_move(&mut self, delta: i32) {
        let Some(p) = self.network_picker.as_mut() else {
            return;
        };
        p.sel = (p.sel as i32 + delta).clamp(0, 2) as usize;
        let idx = p.sel;
        self.network_idx = idx;
    }

    pub fn network_picker_goto(&mut self, idx: usize) {
        let Some(p) = self.network_picker.as_mut() else {
            return;
        };
        if idx <= 2 {
            p.sel = idx;
            self.network_idx = idx;
        }
    }

    /// Close the picker and return `(chosen, original)` networks.
    pub fn take_network_picker(&mut self) -> Option<(usize, usize)> {
        let p = self.network_picker.take()?;
        let chosen = p.sel.min(2);
        self.network_idx = chosen;
        Some((chosen, p.origin.min(2)))
    }

    /// `esc`: put back the network the picker opened on.
    pub fn cancel_network_picker(&mut self) {
        if let Some(p) = self.network_picker.take() {
            self.network_idx = p.origin.min(2);
        }
    }

    // -- fiat ------------------------------------------------------------

    /// The picker's rows in the order it shows them: the dollar first,
    /// because it is what the quote defaults to and Enter must be able to
    /// mean "the usual one"; then whatever was pinned with `p`, in the
    /// order it was pinned; then the rest of the table. `s` swaps that for
    /// code A–Z, which is the order someone hunting for a code already has
    /// in their head. Whatever has been typed narrows either order. One
    /// set of rows — the highlight, the click targets and the drawing all
    /// read this, so they cannot disagree.
    pub fn fiat_rows(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        let mut rows: Vec<(&'static str, &'static str, &'static str)> = Vec::new();
        let mut add = |wanted: &str| {
            if let Some(row) = price::all().find(|(code, _, _)| *code == wanted) {
                if !rows.iter().any(|(code, _, _)| code == &row.0) {
                    rows.push(row);
                }
            }
        };
        add("usd");
        for code in &self.fiat_favorites {
            add(code);
        }
        for (code, _, _) in price::all() {
            add(code);
        }
        let Some(picker) = &self.fiat_picker else {
            return rows;
        };
        if picker.alpha {
            rows.sort_by_key(|(code, _, _)| *code);
        }
        let query = picker.query.trim().to_lowercase();
        if !query.is_empty() {
            rows.retain(|(code, prefix, name)| Self::fiat_row_matches(code, prefix, name, &query));
        }
        rows
    }

    /// Code, name and prefix, case-insensitively: `cad` and `canadian`
    /// should both land on the same row, and someone who remembers the
    /// sign but not the code can type `CA$`.
    fn fiat_row_matches(code: &str, prefix: &str, name: &str, query: &str) -> bool {
        code.contains(query)
            || name.to_lowercase().contains(query)
            || prefix.to_lowercase().contains(query)
    }

    fn fiat_query_matches(query: &str) -> bool {
        price::all().any(|(code, prefix, name)| Self::fiat_row_matches(code, prefix, name, query))
    }

    /// True when `c` cannot be another letter of the search but there is
    /// a row to act on. Typing `canadian` and pressing `p` should pin
    /// CAD, not make `canadianp`, which matches nothing; `swiss` and `s`
    /// sort for the same reason. A key the search can still grow with
    /// stays a letter, so `php`, `pkr` and `gbp` are typeable exactly as
    /// before.
    pub fn fiat_command_letter(&self, c: char) -> bool {
        let Some(picker) = &self.fiat_picker else {
            return false;
        };
        let query = picker.query.trim().to_lowercase();
        // With nothing typed there is no search to protect, and with no
        // match there is no row to pin: both stay a plain keystroke.
        if query.is_empty() || !Self::fiat_query_matches(&query) {
            return false;
        }
        let mut widened = query;
        widened.push(c.to_ascii_lowercase());
        !Self::fiat_query_matches(&widened)
    }

    /// `/fiat` on its own: the list, opened on the top row — the dollar —
    /// with the currency already in use marked by a dot instead of
    /// scrolled to. The popular rows are what most visits are for, and a
    /// list that opens halfway down hides them.
    pub fn open_fiat_picker(&mut self, current: Option<&str>) {
        let current = current.and_then(price::currency);
        self.fiat_picker = Some(FiatPicker {
            sel: 0,
            current,
            query: String::new(),
            alpha: false,
        });
        // The list owns the keyboard now; leaving `/fiat` in the prompt
        // would make the next Enter run the command again.
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    /// Walk the list. Nothing is fetched here: a poll per keystroke is how
    /// a rate-limited API starts refusing every request.
    pub fn fiat_picker_move(&mut self, delta: i32) {
        let Some(mut picker) = self.fiat_picker.take() else {
            return;
        };
        let n = self.fiat_rows().len().max(1) as i32;
        picker.sel = (picker.sel as i32 + delta).rem_euclid(n) as usize;
        self.fiat_picker = Some(picker);
    }

    pub fn fiat_picker_goto(&mut self, i: usize) {
        let Some(mut picker) = self.fiat_picker.take() else {
            return;
        };
        picker.sel = i.min(self.fiat_rows().len().saturating_sub(1));
        self.fiat_picker = Some(picker);
    }

    /// A printable key narrows the list. The highlight goes back to the
    /// top because the old index pointed into a list that no longer
    /// exists — the first match is what typing is aiming at.
    pub fn fiat_picker_type(&mut self, c: char) {
        let Some(picker) = self.fiat_picker.as_mut() else {
            return;
        };
        picker.query.push(c);
        picker.sel = 0;
    }

    /// Backspace erases one character of the filter, and keeps the
    /// highlight on the first row the wider list offers.
    pub fn fiat_picker_backspace(&mut self) {
        let Some(picker) = self.fiat_picker.as_mut() else {
            return;
        };
        picker.query.pop();
        picker.sel = 0;
    }

    /// `esc`: the first press clears what was typed, the second closes the
    /// list. True when a filter was cleared, so the caller can leave the
    /// list open.
    pub fn fiat_picker_escape(&mut self) -> bool {
        let Some(picker) = self.fiat_picker.as_mut() else {
            return false;
        };
        if picker.query.is_empty() {
            return false;
        }
        picker.query.clear();
        picker.sel = 0;
        true
    }

    /// `s`: the ordered list (dollar, pins, table) or code A–Z. The
    /// highlight stays on the currency it was on, because a sort is not a
    /// selection. Returns the new mode: true for A–Z.
    pub fn toggle_fiat_sort(&mut self) -> Option<bool> {
        let code = {
            let picker = self.fiat_picker.as_ref()?;
            self.fiat_rows().get(picker.sel).map(|(code, _, _)| *code)
        };
        let alpha = {
            let picker = self.fiat_picker.as_mut()?;
            picker.alpha = !picker.alpha;
            picker.alpha
        };
        if let Some(code) = code {
            let at = self
                .fiat_rows()
                .iter()
                .position(|(c, _, _)| *c == code)
                .unwrap_or(0);
            if let Some(picker) = self.fiat_picker.as_mut() {
                picker.sel = at;
            }
        }
        Some(alpha)
    }

    /// Whether the list is sorted A–Z, for the hint row to say.
    pub fn fiat_alpha(&self) -> bool {
        self.fiat_picker.as_ref().is_some_and(|p| p.alpha)
    }

    /// What has been typed so far, for the filter row to show.
    pub fn fiat_query(&self) -> &str {
        self.fiat_picker
            .as_ref()
            .map(|p| p.query.as_str())
            .unwrap_or("")
    }

    /// `p`: pin the highlighted currency under the dollar, or drop it from
    /// there again. Returns the code and whether it is pinned now, so the
    /// caller can say which happened — and the row moves, so the highlight
    /// follows it rather than staying on whatever took its place.
    pub fn toggle_fiat_favorite(&mut self) -> Option<(&'static str, bool)> {
        let picker = self.fiat_picker.as_ref()?;
        let code = self.fiat_rows().get(picker.sel)?.0;
        let pinned = match self.fiat_favorites.iter().position(|c| *c == code) {
            Some(i) => {
                self.fiat_favorites.remove(i);
                false
            }
            None => {
                self.fiat_favorites.push(code);
                true
            }
        };
        let at = self
            .fiat_rows()
            .iter()
            .position(|(c, _, _)| *c == code)
            .unwrap_or(0);
        if let Some(picker) = self.fiat_picker.as_mut() {
            picker.sel = at;
        }
        Some((code, pinned))
    }

    /// `esc`: nothing was chosen, so nothing changes. The quote in use
    /// keeps running.
    pub fn cancel_fiat_picker(&mut self) {
        self.fiat_picker = None;
    }

    /// Close the list and return the code to quote. The rows are read
    /// before the picker is dropped: they are filtered by what was typed,
    /// and an empty picker would hand back the unfiltered list.
    pub fn take_fiat_picker(&mut self) -> Option<&'static str> {
        let picker = self.fiat_picker.as_ref()?;
        let code = self.fiat_rows().get(picker.sel).map(|(code, _, _)| *code);
        self.fiat_picker = None;
        code
    }

    /// Open the address book, re-reading the file first. The list is per
    /// network: an address that pays on mainnet is not an address to
    /// paste into a stagenet form.
    pub fn open_contact_picker(&mut self) {
        self.reload_contacts();
        self.contact_picker = Some(ContactPicker { sel: 0 });
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    /// `a` in the address book: start a new contact. The list stays open
    /// behind the form, so esc returns to it instead of closing both.
    pub fn open_contact_add(&mut self) {
        self.contact_add = Some(ContactForm::default());
        self.focus = Some(Focus::ContactName);
    }

    pub fn cancel_contact_add(&mut self) {
        self.contact_add = None;
        self.focus = None;
    }

    /// Re-read this network's contacts from disk.
    pub fn reload_contacts(&mut self) {
        self.contacts = contacts::load(nodes::network_of(self.network_idx));
        if let Some(picker) = self.contact_picker.as_mut() {
            picker.sel = picker.sel.min(self.contacts.len().saturating_sub(1));
        }
    }

    pub fn contact_picker_move(&mut self, delta: i32) {
        let Some(mut picker) = self.contact_picker.take() else {
            return;
        };
        let n = self.contacts.len().max(1) as i32;
        picker.sel = (picker.sel as i32 + delta).rem_euclid(n) as usize;
        self.contact_picker = Some(picker);
    }

    pub fn cancel_contact_picker(&mut self) {
        self.contact_picker = None;
    }

    /// Close the list and return the highlighted contact. `None` on an
    /// empty list, so Enter there does nothing instead of copying a
    /// stale row that is no longer on screen.
    pub fn take_contact_picker(&mut self) -> Option<contacts::Contact> {
        let picker = self.contact_picker.as_ref()?;
        let contact = self.contacts.get(picker.sel).cloned();
        self.contact_picker = None;
        contact
    }

    /// The asset rows on screen: the catalogue narrowed by the search.
    /// A ticker matches, its name matches, and so does the chain — typing
    /// `tron` is how someone who thinks in networks finds Tether.
    pub fn asset_rows(&self) -> Vec<swap::Asset> {
        let Some(picker) = &self.asset_picker else {
            return Vec::new();
        };
        self.swap_assets
            .iter()
            .filter(|a| a.matches(&picker.query))
            .cloned()
            .collect()
    }

    /// Open the asset list for one side, highlighting what that side
    /// already holds so Enter on a field is a look at the choice rather
    /// than a reset of it.
    pub fn open_asset_picker(&mut self, side: SwapSide) {
        let (ticker, net) = match side {
            SwapSide::Sell => (
                self.swap.from.clone(),
                self.swap.net_of(true, &self.swap_assets),
            ),
            SwapSide::Buy => (
                self.swap.to.clone(),
                self.swap.net_of(false, &self.swap_assets),
            ),
        };
        let at = self
            .swap_assets
            .iter()
            .position(|a| a.ticker.eq_ignore_ascii_case(ticker.trim()) && a.network == net);
        self.asset_picker = Some(AssetPicker {
            side,
            sel: at.unwrap_or(0),
            query: String::new(),
        });
        // The list owns the keyboard; leaving `/swap` in the prompt would
        // make the next Enter run the command again.
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    /// `↑↓` on a sell or buy field: the next chain this ticker is offered
    /// on. A ticker on one chain has nothing to walk, so the keys do
    /// nothing there rather than pretending a choice exists.
    pub fn step_net(&mut self, from_side: bool, delta: i32) {
        let ticker = if from_side {
            self.swap.from.trim().to_lowercase()
        } else {
            self.swap.to.trim().to_lowercase()
        };
        let nets: Vec<String> = self
            .swap_assets
            .iter()
            .filter(|a| a.ticker == ticker)
            .map(|a| a.network.clone())
            .collect();
        if nets.len() < 2 {
            return;
        }
        let now = self.swap.net_of(from_side, &self.swap_assets);
        let at = nets.iter().position(|n| *n == now).unwrap_or(0) as i32;
        let next = nets[((at + delta).rem_euclid(nets.len() as i32)) as usize].clone();
        if from_side {
            self.swap.from_net = next;
        } else {
            self.swap.to_net = next;
        }
        // The quote priced the old chain, so it is not this pair's quote.
        self.swap.rate = None;
        self.swap.trade = None;
        self.swap.message.clear();
    }

    pub fn asset_picker_move(&mut self, delta: i32) {
        if self.asset_picker.is_none() {
            return;
        }
        // Counted while the picker is still open: the rows are filtered
        // by the query it holds, so a closed picker has no rows to walk.
        let n = self.asset_rows().len().max(1) as i32;
        if let Some(picker) = self.asset_picker.as_mut() {
            picker.sel = (picker.sel as i32 + delta).rem_euclid(n) as usize;
        }
    }

    pub fn asset_picker_goto(&mut self, i: usize) {
        if self.asset_picker.is_none() {
            return;
        }
        let last = self.asset_rows().len().saturating_sub(1);
        if let Some(picker) = self.asset_picker.as_mut() {
            picker.sel = i.min(last);
        }
    }

    /// A letter narrows the list and sends the highlight back to the top:
    /// the old index pointed into rows that are no longer there.
    pub fn asset_picker_type(&mut self, c: char) {
        let Some(picker) = self.asset_picker.as_mut() else {
            return;
        };
        picker.query.push(c);
        picker.sel = 0;
    }

    pub fn asset_picker_backspace(&mut self) {
        let Some(picker) = self.asset_picker.as_mut() else {
            return;
        };
        picker.query.pop();
        picker.sel = 0;
    }

    /// `esc`: the first press clears the search, the second closes.
    pub fn asset_picker_escape(&mut self) -> bool {
        let Some(picker) = self.asset_picker.as_mut() else {
            return false;
        };
        if picker.query.is_empty() {
            return false;
        }
        picker.query.clear();
        picker.sel = 0;
        true
    }

    pub fn cancel_asset_picker(&mut self) {
        self.asset_picker = None;
    }

    /// Close the list and take the highlighted asset into its side. The
    /// ticker and the chain are set together, so a field can never name a
    /// ticker on a chain that ticker is not offered on. A quote made for
    /// the old pair is dropped: it priced a different swap.
    pub fn take_asset_picker(&mut self) -> Option<(SwapSide, swap::Asset)> {
        let picker = self.asset_picker.as_ref()?;
        let (side, asset) = (
            picker.side,
            // Only the taken row is cloned; the old code cloned the
            // whole filtered list to reach one element.
            self.swap_assets
                .iter()
                .filter(|a| a.matches(&picker.query))
                .nth(picker.sel)
                .cloned()?,
        );
        self.asset_picker = None;
        match side {
            SwapSide::Sell => {
                self.swap.from = asset.ticker.clone();
                self.swap.from_net = asset.network.clone();
            }
            SwapSide::Buy => {
                self.swap.to = asset.ticker.clone();
                self.swap.to_net = asset.network.clone();
                // A payout address is coin-specific, so it cannot survive
                // a change of what is being bought. The receive pane's
                // own XMR address needs no clearing: it is picked again
                // when the buy side is xmr.
            }
        }
        self.swap.rate = None;
        self.swap.trade = None;
        self.swap.message.clear();
        Some((side, asset))
    }

    /// The receive-to rows: main first, then every address handed out,
    /// then the row that hands out the next one.
    pub fn payout_rows(&self) -> Vec<(String, PayoutChoice)> {
        let mut rows = vec![("main address".to_string(), PayoutChoice::Address(None))];
        for minor in 1..=self.view.known {
            let label = self
                .view
                .labels
                .get(&(0, minor))
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("subaddress 0/{minor}"));
            rows.push((
                format!("{label} · 0/{minor}"),
                PayoutChoice::Address(Some(minor)),
            ));
        }
        rows.push(("+ new subaddress".to_string(), PayoutChoice::New));
        rows
    }

    /// Open the receive-to list on the address the form is paying now.
    pub fn open_payout_picker(&mut self) {
        let sel = self.payout_rows().iter().position(|(_, c)| {
            *c == PayoutChoice::Address((self.receive_shown() > 0).then(|| self.receive_shown()))
        });
        self.payout_picker = Some(PayoutPicker {
            sel: sel.unwrap_or(0),
        });
        self.prompt.clear();
        self.menu_sel = 0;
        self.focus = None;
    }

    pub fn payout_picker_move(&mut self, delta: i32) {
        let Some(mut picker) = self.payout_picker.take() else {
            return;
        };
        let n = self.payout_rows().len().max(1) as i32;
        picker.sel = (picker.sel as i32 + delta).rem_euclid(n) as usize;
        self.payout_picker = Some(picker);
    }

    pub fn payout_picker_goto(&mut self, i: usize) {
        if self.payout_picker.is_none() {
            return;
        }
        let last = self.payout_rows().len().saturating_sub(1);
        if let Some(picker) = self.payout_picker.as_mut() {
            picker.sel = i.min(last);
        }
    }

    pub fn cancel_payout_picker(&mut self) {
        self.payout_picker = None;
    }

    /// Close the list and take the highlighted choice. `None` on an empty
    /// list; the new-subaddress row is never empty, so Enter there always
    /// means the same thing.
    pub fn take_payout_picker(&mut self) -> Option<PayoutChoice> {
        let picker = self.payout_picker.as_ref()?;
        let choice = self.payout_rows().get(picker.sel).map(|(_, c)| *c)?;
        self.payout_picker = None;
        Some(choice)
    }

    // -- rendering -------------------------------------------------------

    pub fn draw(&self, f: &mut Frame) {
        // Click targets describe this frame only.
        self.hits.borrow_mut().clear();
        let area = f.area();
        f.render_widget(
            Block::default().style(Style::default().bg(theme::palette().bg)),
            area,
        );

        // The tab row is drawn only when every tab fits whole: a row cut at
        // the last tab hides the newest screen from the one place that names
        // it, and the names change width with the language.
        let show_tabs =
            self.unlocked && area.height >= 26 && area.width >= tabs_width(crate::i18n::current());
        // Let the `/` palette expand with the terminal height while leaving
        // room for the header, tabs, hero/body, borders and footer; when more
        // commands match than fit, `draw_palette` scrolls through all of them.
        let chrome = 1 + u16::from(show_tabs) + 1 + 2;
        let max_palette = area
            .height
            .saturating_sub(chrome + 8)
            .max((MENU_MAX as u16).min(area.height.saturating_sub(chrome)))
            as usize;
        let palette_rows = if self.menu_open() {
            self.menu_matches().len().min(max_palette) as u16
        } else {
            0
        };
        let rows = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(if show_tabs { 1 } else { 0 }),
            Constraint::Min(0),
            Constraint::Length(if palette_rows > 0 {
                palette_rows + 2
            } else {
                0
            }),
            Constraint::Length(1),
        ])
        .split(area);

        self.draw_title(f, rows[0]);
        if show_tabs {
            self.draw_tabs(f, rows[1]);
        }
        let body = rows[2];
        let (pane_body, drawer_area) = if self.unlocked
            && self.debug_drawer
            && self.pane != Pane::Debug
            && body.height >= 12
        {
            let split = Layout::vertical([Constraint::Percentage(55), Constraint::Percentage(45)])
                .split(body);
            (split[0], Some(split[1]))
        } else {
            (body, None)
        };
        let body = pane_body;

        // Draw overlays in the exact same precedence order as `handle_key`
        // and `active_overlay`, guarding wallet-scoped overlays behind
        // `self.unlocked` so they can never render over the lock screen.
        let mut cursor = None;
        if self.pending_backup.is_some() {
            self.draw_backup(f, body);
        } else if self.unlocked && self.node_opts.is_some() {
            self.draw_node_opts(f, body);
        } else if self.add_node.is_some() {
            cursor = self.draw_add_node(f, body);
        } else if self.unlocked && self.pw_change.is_some() {
            cursor = self.draw_password(f, body);
        } else if self.unlocked && self.delete_account_card.is_some() {
            cursor = self.draw_delete_account(f, body);
        } else if self.wallet_file_card.is_some() {
            cursor = self.draw_wallet_file(f, body);
        } else if self.unlocked && self.seed_card.is_some() {
            cursor = self.draw_seed(f, body);
        } else if self.unlocked && self.donate_card.is_some() {
            cursor = self.draw_donate(f, body);
        } else if self.unlocked && self.request_card.is_some() {
            cursor = self.draw_request(f, body);
        } else if self.unlocked && (self.contact_add.is_some() || self.contact_picker.is_some()) {
            cursor = self.draw_contact_picker(f, body);
        } else if self.unlocked && self.asset_picker.is_some() {
            self.draw_asset_picker(f, body);
        } else if self.unlocked && self.payout_picker.is_some() {
            self.draw_payout_picker(f, body);
        } else if self.fiat_picker.is_some() {
            self.draw_fiat_picker(f, body);
        } else if self.unlocked && (self.keys_card.is_some() || self.keys_auth.is_some()) {
            cursor = self.draw_keys_card(f, body);
        } else if self.unlocked && self.account_picker.is_some() {
            self.draw_account_picker(f, body);
        } else if self.lang_picker.is_some() {
            self.draw_lang_picker(f, body);
        } else if self.theme_picker.is_some() {
            self.draw_theme_picker(f, body);
        } else if self.fee_picker.is_some() {
            self.draw_fee_picker(f, body);
        } else if self.network_picker.is_some() {
            self.draw_network_picker(f, body);
        } else if self.show_help {
            self.draw_help(f, body);
        } else if !self.unlocked {
            cursor = match self.lock_pane {
                Some(Pane::Node) => self.draw_node(f, body),
                _ if self.form_open => self.draw_unlock(f, body),
                _ if self.pane == Pane::Debug => self.draw_debug(f, body),
                _ => {
                    self.draw_welcome(f, body);
                    None
                }
            };
        } else if self.pane == Pane::Balance && !self.show_tx {
            self.draw_welcome(f, body);
        } else {
            cursor = match self.pane {
                Pane::Balance => self.draw_balance(f, body),
                Pane::Send => self.draw_send(f, body),
                Pane::Receive => self.draw_receive(f, body),
                Pane::Swap => self.draw_swap(f, body),
                Pane::Node => self.draw_node(f, body),
                Pane::Local => self.draw_local(f, body),
                Pane::Miner => self.draw_miner(f, body),
                Pane::Outputs => self.draw_outputs(f, body),
                Pane::Debug => self.draw_debug(f, body),
            };
        }

        if let Some(drawer) = drawer_area {
            let _ = self.draw_debug(f, drawer);
        }
        if palette_rows > 0 {
            self.draw_palette(f, rows[3]);
        }
        let footer_cursor = self.draw_footer(f, rows[4]);
        // One cursor, and it belongs to whatever owns the keyboard: the
        // focused field, else the `/` prompt.
        let cursor = if self.focus.is_some() {
            cursor.or(footer_cursor)
        } else {
            footer_cursor
        };
        if let Some(pos) = cursor {
            f.set_cursor_position(pos);
        }
    }

    fn draw_tabs(&self, f: &mut Frame, area: Rect) {
        let lang = crate::i18n::current();
        self.draw_tabs_for(f, area, lang);
    }

    /// `draw_tabs` with the language as an argument, so a test can draw the
    /// row in every language without moving the process-global setting the
    /// other render tests draw with.
    pub(crate) fn draw_tabs_for(&self, f: &mut Frame, area: Rect, lang: crate::i18n::Lang) {
        let tabs_spec = tab_spec(lang);
        let selected = tabs_spec
            .iter()
            .position(|(_, _, p)| *p == self.pane)
            .unwrap_or(0);
        let titles: Vec<Line> = tabs_spec
            .iter()
            .enumerate()
            .map(|(i, (num, name, _))| {
                if i == selected {
                    Line::from(vec![
                        Span::styled(format!(" {num} "), theme::accent_bold()),
                        Span::styled(
                            format!("{name} "),
                            theme::text().add_modifier(Modifier::BOLD),
                        ),
                    ])
                } else {
                    Line::from(vec![
                        Span::styled(format!(" {num} "), theme::accent_soft()),
                        Span::styled(format!("{name} "), theme::muted()),
                    ])
                }
            })
            .collect();
        let tabs = Tabs::new(titles)
            .select(selected)
            .style(Style::default().bg(theme::palette().bg))
            .highlight_style(Style::default().bg(theme::palette().surface))
            .divider(Span::styled("·", theme::rule()))
            .padding("", "");
        f.render_widget(tabs, area);

        // Register click targets matching each tab's rendered width.
        let mut x = area.x;
        for (i, (num, name, pane)) in tabs_spec.iter().enumerate() {
            let w = (Line::from(format!(" {num} {name} ")).width() as u16)
                .min(area.right().saturating_sub(x));
            if w > 0 {
                self.hit(Rect::new(x, area.y, w, 1), Hit::Tab(*pane));
            }
            x = x.saturating_add(w);
            if i + 1 < tabs_spec.len() {
                x = x.saturating_add(1); // divider
            }
        }
    }

    fn draw_title(&self, f: &mut Frame, area: Rect) {
        let v = &self.view;
        // The row is one line, so both halves have to know what fits:
        // segments drop from the right before they collide with the left.
        let mut left = vec![Span::styled(
            " xmrtui",
            theme::text().add_modifier(Modifier::BOLD),
        )];
        if area.width >= 44 {
            left.push(Span::styled("  ·  ", theme::rule()));
            left.push(Span::styled(
                format!("{}  ·  ", self.network_name()),
                theme::accent_bold(),
            ));
        }
        // The status is tracked, not inferred: a set URL with no tip is
        // either still dialling or already failed, never "0% progress".
        //
        // The node is named beside the state, but only once unlocked: the
        // lock screen has a dedicated node row with its height and probe,
        // and repeating it above the tagline would crowd both.
        let node = self.node_short_label();
        let show_node = self.unlocked && area.width >= 56 && !node.is_empty();
        let mut named_in_status = false;
        match (&self.daemon.status, self.daemon.url.is_empty(), v.tip) {
            (_, true, _) => {
                left.push(Span::styled(
                    format!("○ {}", crate::i18n::tr("no daemon")),
                    theme::muted(),
                ));
            }
            (ConnStatus::Failed, _, _) => {
                let why = if self.daemon.error.is_empty() {
                    "failed".to_string()
                } else {
                    self.daemon.error.clone()
                };
                left.push(Span::styled(format!("✗ {why}"), theme::err()));
            }
            (_, _, tip) if tip > 0 && !self.unlocked => {
                // A tip with no wallet open: the chain is reachable, but
                // nothing is syncing — sync means wallet scanning, and
                // `scanned` is 0 until a wallet exists.
                left.push(Span::styled(
                    format!("● {}", crate::i18n::tr("connected")),
                    theme::ok(),
                ));
            }
            // `scanned` is one past the last scanned block, so a wallet
            // that has the tip block is only done at `tip + 1` — and only
            // against a tip that was read recently.
            (_, _, tip) if tip > 0 && !v.partial && v.scanned > tip && self.tip_fresh() => {
                left.push(Span::styled(
                    format!("● {}", crate::i18n::tr("synced")),
                    theme::ok(),
                ));
            }
            (_, _, tip) if tip > 0 && !v.partial && v.scanned > tip => {
                // Caught up with a height nobody has re-read: the chain
                // has probably mined since, so this is not the head.
                let age = self
                    .tip_age_text()
                    .unwrap_or_else(|| crate::i18n::tr("a while").to_string());
                left.push(Span::styled(
                    format!(
                        "● {} {age} {}",
                        crate::i18n::tr("tip"),
                        crate::i18n::tr("old")
                    ),
                    theme::muted(),
                ));
            }
            (_, _, 0) => {
                if show_node {
                    // The label is friendlier than the clipped host and is
                    // what the node list and hero use.
                    left.push(Span::styled(
                        format!("… {} {node}", crate::i18n::tr("connecting")),
                        theme::muted(),
                    ));
                    named_in_status = true;
                } else {
                    let host = self
                        .daemon
                        .url
                        .trim_start_matches("http://")
                        .trim_start_matches("https://");
                    left.push(Span::styled(
                        format!(
                            "… {} {}",
                            crate::i18n::tr("connecting"),
                            theme::clip(host, 32)
                        ),
                        theme::muted(),
                    ));
                }
            }
            _ => {
                // The draw loop already ticks every 100ms, so the spinner
                // advances without any extra wakeup.
                let i = (self.born.elapsed().as_millis() / SPIN_MS) as usize % theme::SPIN.len();
                left.push(Span::styled(
                    format!(
                        "{} {} {}%",
                        theme::SPIN[i],
                        crate::i18n::tr(v.phase.word()),
                        v.scan_pct
                    ),
                    theme::accent(),
                ));
            }
        }
        // A failed dial already has a sentence; the node name would make it
        // longer without answering which host failed (the error names it).
        let mut node_appended = false;
        if show_node && !named_in_status && self.daemon.status != ConnStatus::Failed {
            left.push(Span::styled(" · ", theme::rule()));
            left.push(Span::styled(node, theme::muted()));
            node_appended = true;
        }
        // `scanned` only exists once a wallet is open; before that it
        // is a permanent 0 that reads as stuck progress. Speed is pushed
        // first so a narrow pane drops tip and scanned before it.
        let mut right: Vec<String> = Vec::new();
        if v.tip > 0 && self.unlocked {
            // Only while there is work left: a caught-up wallet has no
            // time to count down, whatever the last measurement said. And
            // only once a rate has been measured — a scan that has not been
            // sampled yet is not a stalled one.
            if v.partial || v.scanned <= v.tip {
                if v.rate > 0.0 {
                    right.push(rate_text(v.rate));
                } else if v.rate_known {
                    right.push(crate::i18n::tr("stalled").to_string());
                }
                if let Some(eta) = v.eta {
                    right.push(format!("eta {}", eta_text(eta)));
                }
            }
            right.push(crate::trf!(
                "{} {}",
                crate::i18n::tr("tip"),
                theme::num(v.tip)
            ));
            if !self.tip_fresh() {
                if let Some(age) = self.tip_age_text() {
                    right.push(format!("{age} {}", crate::i18n::tr("old")));
                }
            }
            right.push(crate::trf!(
                "{} {}",
                crate::i18n::tr("scanned"),
                theme::num(v.scanned)
            ));
        } else if v.tip > 0 {
            right.push(crate::trf!(
                "{} {}",
                crate::i18n::tr("tip"),
                theme::num(v.tip)
            ));
        } else {
            right.push(crate::i18n::tr("waiting for a daemon").to_string());
        }
        // The fiat quote is kept ahead of the chain's counters when the
        // row is narrow: losing the rate is the user-visible failure, while
        // tip/scanned can be read in the balance card. Chain segments are
        // trimmed from the end first; only if the quote alone still does
        // not fit does it yield.
        let fiat = v.fiat.as_deref();
        let mut left_w: usize = left.iter().map(|s| s.content.chars().count()).sum();
        let mut right_text = right.join(" · ");
        let with_fiat = |chain: &str, fiat: Option<&str>| -> String {
            match (chain.is_empty(), fiat) {
                (true, Some(f)) => f.to_string(),
                (false, Some(f)) => format!("{chain} · {f}"),
                (_, None) => chain.to_string(),
            }
        };
        while left_w + with_fiat(&right_text, fiat).chars().count() + 3 > area.width as usize {
            if right.pop().is_some() {
                right_text = right.join(" · ");
            } else {
                break;
            }
        }
        // If a long node name on the left still crowds out the fiat quote,
        // drop the node suffix from the title bar first: the hero card right
        // below already names the node, whereas losing the quote leaves no
        // rate on screen.
        if fiat.is_some()
            && node_appended
            && left_w + with_fiat(&right_text, fiat).chars().count() + 3 > area.width as usize
        {
            left.truncate(left.len().saturating_sub(2));
            left_w = left.iter().map(|s| s.content.chars().count()).sum();
        }
        let mut final_right = with_fiat(&right_text, fiat);
        if fiat.is_some() && left_w + final_right.chars().count() + 3 > area.width as usize {
            final_right = right_text.clone();
        }
        f.render_widget(Paragraph::new(Line::from(left)).style(theme::bar()), area);
        if !final_right.is_empty() {
            f.render_widget(
                Paragraph::new(Line::styled(format!(" {final_right} "), theme::muted()))
                    .style(theme::bar())
                    .alignment(Alignment::Right),
                area,
            );
        }
    }

    fn draw_palette(&self, f: &mut Frame, area: Rect) {
        let matches = self.menu_matches();
        let sel = self.menu_sel.min(matches.len().saturating_sub(1));
        let visible = area.height.saturating_sub(2) as usize;
        let scrollable = matches.len() > visible && visible > 0;
        let title = if scrollable {
            format!(
                "{} · {}/{} · ↑↓",
                crate::i18n::tr("commands"),
                sel + 1,
                matches.len()
            )
        } else {
            crate::i18n::tr("commands").to_string()
        };
        let inner = card(f, area, &title);
        let visible = inner.height as usize;
        if visible == 0 || matches.is_empty() {
            return;
        }
        let top = sel
            .saturating_sub(visible.saturating_sub(1))
            .min(matches.len().saturating_sub(visible.min(matches.len())));
        let scrollable = matches.len() > visible;
        let row_w = inner.width.saturating_sub(u16::from(scrollable));
        for (i, m) in matches.iter().enumerate().skip(top).take(visible) {
            let active = i == sel;
            let name = format!("/{}", m.name);
            let mut desc_text = crate::i18n::tr(m.desc).to_string();
            let extra: Vec<String> = m
                .aliases()
                .iter()
                .filter(|a| !desc_text.contains(&format!("/{a}")))
                .map(|a| format!("/{a}"))
                .collect();
            if !extra.is_empty() {
                desc_text.push_str(&format!(" (aliases: {})", extra.join(", ")));
            }
            let desc = theme::clip(
                &desc_text,
                (row_w as usize).saturating_sub(name.chars().count().max(11) + 3),
            );
            let (name_st, desc_st) = if active {
                (theme::chip(), theme::chip())
            } else {
                (theme::text(), theme::muted())
            };
            let mut spans = vec![
                Span::raw(" "),
                Span::styled(format!("{name:<11}"), name_st),
                Span::styled(format!(" {desc}"), desc_st),
            ];
            if active {
                // Pad the highlighted row out to the full width so the
                // chip reads as a solid bar.
                let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
                spans.push(Span::styled(
                    " ".repeat((row_w as usize).saturating_sub(used)),
                    theme::chip(),
                ));
            }
            let row = Rect::new(inner.x, inner.y + (i - top) as u16, row_w, 1);
            self.hit(row, Hit::Menu(i));
            f.render_widget(Paragraph::new(Line::from(spans)), row);
        }
        if scrollable {
            render_scrollbar(f, inner, matches.len(), sel);
        }
    }

    /// Style a footer hint string (`"tab field  enter quote  ·  esc back"`) so
    /// key tokens stand out in accent bold while labels stay muted and `·`
    /// dividers stay subtle — preserving exact character positions.
    fn styled_hints(hints: &str) -> Line<'static> {
        let mut spans = vec![Span::styled(" ".to_string(), theme::muted())];
        for (gi, group) in hints.split("  ·  ").enumerate() {
            if gi > 0 {
                spans.push(Span::styled("  ·  ".to_string(), theme::rule()));
            }
            for (pi, part) in group.split("  ").enumerate() {
                if pi > 0 {
                    spans.push(Span::styled("  ".to_string(), theme::muted()));
                }
                if let Some((key, rest)) = part.split_once(' ') {
                    spans.push(Span::styled(key.to_string(), theme::accent_bold()));
                    spans.push(Span::styled(format!(" {rest}"), theme::muted()));
                } else {
                    spans.push(Span::styled(part.to_string(), theme::accent_bold()));
                }
            }
        }
        Line::from(spans)
    }

    fn draw_footer(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let typing = !self.prompt.is_empty() || self.naming.is_some() || self.out_naming.is_some();
        let prefix = if self.naming.is_some() {
            crate::trf!(" name sub {}: ", self.naming.unwrap_or(0))
        } else if self.out_naming.is_some() {
            crate::i18n::tr(" name coin: ").to_string()
        } else {
            " ".to_string()
        };
        let left = if typing {
            Line::from(vec![
                Span::styled(prefix.clone(), theme::accent_bold()),
                Span::styled(self.prompt.clone(), theme::text()),
            ])
        } else {
            let base = crate::i18n::tr(self.hints());
            let hint = if self.footer_has_debug_hint() {
                // Lead with the drawer toggle so the right-aligned status
                // cannot cover it on panes with a long hint row.
                format!("` debug  ·  {base}")
            } else {
                base.to_string()
            };
            Self::styled_hints(&hint)
        };
        f.render_widget(Paragraph::new(left).style(theme::bar()), area);
        // Right-aligned so a long scan status does not paint over the
        // hint on the left of the same row.
        f.render_widget(
            Paragraph::new(self.status_line())
                .style(theme::bar())
                .alignment(Alignment::Right),
            area,
        );
        // The prompt cursor only matters when no field has the keyboard.
        if typing && self.focus.is_none() {
            let col = prefix.chars().count() as u16 + self.prompt.chars().count() as u16;
            Some(Position::new(area.x + col, area.y))
        } else {
            None
        }
    }

    /// Whether the `` ` `` debug-drawer toggle may act while the current
    /// hint row is showing: unlocked, on a pane (not the debug console
    /// itself) and with no overlay, form or focused field owning the keys.
    fn footer_has_debug_hint(&self) -> bool {
        self.unlocked
            && self.pane != Pane::Debug
            && self.prompt.is_empty()
            && self.naming.is_none()
            && self.out_naming.is_none()
            && self.pending_backup.is_none()
            && !self.show_help
            && self.lock_pane.is_none()
            && !self.form_open
            && self.fiat_picker.is_none()
            && self.keys_auth.is_none()
            && self.keys_card.is_none()
            && self.account_picker.is_none()
            && self.theme_picker.is_none()
            && self.lang_picker.is_none()
            && self.fee_picker.is_none()
            && self.network_picker.is_none()
            && self.asset_picker.is_none()
            && self.payout_picker.is_none()
            && self.contact_picker.is_none()
            && self.node_opts.is_none()
            && self.donate_card.is_none()
            && self.delete_account_card.is_none()
            && self.wallet_file_card.is_none()
            && self.seed_card.is_none()
            && self.pw_change.is_none()
            && self.request_card.is_none()
            && self.add_node.is_none()
    }

    /// Context-aware key hints. Kept short so the status on the right of
    /// the same row stays readable.
    fn hints(&self) -> &'static str {
        if self.pending_backup.is_some() {
            return "c copies  enter acknowledge — these words are not saved anywhere else";
        }
        if self.show_help {
            return "esc back";
        }
        // The list is a mode of its own: the dashboard keys below it are
        // not live, so naming them would be a lie. The plain letters are
        // named only once they act, matching the hint inside the card.
        if self.fiat_picker.is_some() {
            return if self.fiat_command_letter('p') {
                "↑↓ pick  enter quote  ·  p pin  s sort  ·  esc"
            } else {
                "type filter  ↑↓ pick  enter quote  ·  esc"
            };
        }
        if self.keys_card.is_some() {
            return "b backup  ·  v copy view key  ·  s copy spend key  ·  esc close";
        }
        if self.keys_auth.is_some() {
            return "type the file password  enter reveals  esc cancels";
        }
        if self.account_picker.is_some() {
            return "↑↓ pick  enter switch/create  esc close";
        }
        if self.theme_picker.is_some()
            || self.lang_picker.is_some()
            || self.fee_picker.is_some()
            || self.network_picker.is_some()
        {
            return "↑↓ preview  enter apply  esc cancel";
        }
        if self.asset_picker.is_some() {
            return "type filter  ↑↓ pick  enter take  ·  esc";
        }
        if self.payout_picker.is_some() {
            return "↑↓ pick  enter take  ·  esc";
        }
        if self.add_node.is_some() {
            return "tab field  enter connect  esc cancel";
        }
        if self.lock_pane == Some(Pane::Node) {
            return "↑↓ pick  enter  a add  n net  r re-test  tab custom  esc back";
        }
        if self.pw_change.is_some() {
            return "tab field  enter change  esc cancel";
        }
        if self.delete_account_card.is_some() {
            return "type the file password  enter deletes  esc cancels";
        }
        if let Some(card) = &self.wallet_file_card {
            return match card.action {
                WalletFileAction::Delete => "type the file password  enter deletes  esc cancels",
                WalletFileAction::Rename { .. } => {
                    "type the file password  enter renames  esc cancels"
                }
            };
        }
        if self.seed_card.is_some() {
            return if self.seed_words.is_some() {
                "c copies the words  ·  enter or esc puts them away"
            } else {
                "type the file password  enter reveals  esc cancels"
            };
        }
        if self.form_open {
            return "tab field  enter  esc back";
        }
        // The shelf is the whole screen here, so its one-key actions are
        // named where they are used rather than only in the help card.
        if !self.unlocked && !self.wallet_files.is_empty() {
            return "↑↓ pick  enter unlock  ·  c create  r rename  d delete  ·  q quit";
        }
        if !self.unlocked {
            return "c create  ·  / commands  ·  q quit";
        }
        if self.focus.is_some() {
            // The swap's three address actions are chords, so they work
            // while the payout field owns the keys — which is where they
            // are wanted.
            if self.pane == Pane::Swap {
                // Enter does two things on this form, so the hint names
                // both: a list on the pair and on receive-to, the quote
                // everywhere else. The address actions stay chords: this
                // form's fields take letters, and `n` is one of them. On
                // the amount field `r` re-quotes, because a digit-only
                // field has no use for the letter.
                if self.focus == Some(Focus::SwAmount) {
                    return "tab field  enter quote/create  r re-quote  f rate  g rail  h history  ·  ^n new address";
                }
                return "tab field  enter pick/quote  ↑↓ chain  f rate  h history  ·  ^n new address";
            }
            if self.pane == Pane::Send && self.focus == Some(Focus::SFrom) {
                return "↑↓ pick address  tab field  enter review  esc back";
            }
            if self.pane == Pane::Node {
                return "↑↓ pick  enter  a add  n net  r re-test  tab custom  esc back";
            }
            return "tab next field  enter  esc back";
        }
        // Stealth and the fiat quote are one key each, named here because
        // a toggle nobody can find is a toggle nobody turns off.
        match self.pane {
            // The detail is its own screen: the dashboard toggles would
            // read as if they acted on it, and the way out is the one
            // key the card already names.
            Pane::Balance if self.show_tx => {
                "c copy  ·  o explorer  ·  w close  ·  enter / esc back"
            }
            Pane::Balance if self.stealth => {
                "tab/←→ tabs  ·  type /  ·  s stealth off  ·  w/esc close  ·  q quit"
            }
            Pane::Balance if !self.view.fiat_on && self.view.fiat.is_none() => {
                "tab/←→ tabs  ·  type /  ·  f fiat on  ·  s stealth  ·  w/esc close  ·  q quit"
            }
            Pane::Balance => {
                "tab/←→ tabs  ·  type /  ·  f fiat off  ·  s stealth  ·  w/esc close  ·  q quit"
            }
            Pane::Send => "tab field  ^A batch  ^O contacts  enter review  esc back",
            Pane::Receive => "n new  r name  ^O contacts  ↑↓ switch  ·  c copy  ·  esc back",
            Pane::Swap if self.swap.history_open => {
                "↑↓ select  enter inspect/refresh  d delete  h/esc back"
            }
            Pane::Swap if self.swap.trade.as_ref().is_some_and(|t| t.status.done()) => {
                "c copy address  ·  enter re-quote  ·  h history  ·  tab edit  ·  esc back"
            }
            Pane::Swap if self.swap.trade.is_some() => {
                "c copy address  ·  enter refresh status  ·  h history  ·  tab edit  ·  esc back"
            }
            Pane::Swap => {
                "tab field  enter pick/quote  f rate  h history  ↑↓ chain  ·  ^n new address"
            }
            Pane::Node => "↑↓ pick  enter  a add  n net  r re-test  tab custom  esc back",
            Pane::Local if self.local_service_active => {
                "enter connect  ·  s service  ·  b bootstrap  ·  o settings  ·  esc back"
            }
            Pane::Local => {
                "enter start/connect  ·  x stop  ·  s service  ·  b bootstrap  ·  o settings  ·  esc back"
            }
            Pane::Miner if self.miner_running => "enter stop  p pool  ·  esc back (keeps mining)",
            Pane::Miner => "enter start  p pool  ·  esc back",
            Pane::Outputs => "↑↓ row  ·  r name  ·  f freeze/thaw  ·  s pick for send  ·  esc back",
            Pane::Debug => "clear  ·  status  ·  esc back",
        }
    }

    // -- dashboard -------------------------------------------------------

    /// Once a wallet is open the screen shows *their* money — a hero
    /// balance over the address and the activity, not a menu of features.
    /// Locked, it is a single centered card holding the mark.
    fn draw_welcome(&self, f: &mut Frame, area: Rect) {
        if !self.unlocked {
            self.draw_locked(f, area);
            return;
        }
        let v = &self.view;
        let hero_h = if v.partial { 8 } else { 7 }.min(area.height);
        let rows = Layout::vertical([
            Constraint::Length(hero_h),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(area);
        self.draw_hero(f, rows[0]);
        if rows[2].height < 3 {
            return;
        }
        // Wide terminals read the address and the activity side by side;
        // narrower ones (including 80-column windows, where side-by-side
        // would squeeze the activity card below the 56-col threshold and drop
        // its fiat column) stack them so every column survives.
        if area.width >= 90 {
            let side = (area.width / 3).clamp(30, 44);
            let cols = Layout::horizontal([
                Constraint::Length(side),
                Constraint::Length(2),
                Constraint::Min(0),
            ])
            .split(rows[2]);
            self.draw_address_card(f, cols[0]);
            self.draw_activity_card(f, cols[2]);
        } else {
            let address_h = 6.min(rows[2].height.saturating_sub(3));
            let stack = Layout::vertical([Constraint::Length(address_h), Constraint::Min(0)])
                .split(rows[2]);
            if address_h > 0 {
                self.draw_address_card(f, stack[0]);
            }
            self.draw_activity_card(f, stack[1]);
        }
    }

    fn draw_locked(&self, f: &mut Frame, area: Rect) {
        let w = area.width.saturating_sub(2).min(72);
        let max_h = area.height.saturating_sub(2).min(22);
        // The logo only stays when the list below it fits too: a mark
        // that pushes the one thing the screen is for off the card is
        // decoration, not identity.
        let show_logo = max_h >= LOGO_SM_H + 6 && w >= LOGO_SM_W + 2;
        let logo_h = if show_logo { LOGO_SM_H } else { 0 };
        // The mark, a gap, the tagline and its hint, a gap, then the
        // shelf. Without the gaps the four lines read as one paragraph
        // pressed against the artwork. A single wallet needs no count
        // heading: the one name is the whole list.
        let gap_after_logo = if show_logo { 1 } else { 0 };
        let shelf_head = u16::from(self.wallet_files.len() > 1);
        // The node line sits between the tagline and the shelf: where the
        // app is pointed is part of what this screen is, not a footer
        // note. It is dropped on a card too short to hold it beside a
        // wallet: the shelf is the thing the screen is for.
        let node_h = u16::from(max_h >= 9);
        // The block — mark, tagline, node, shelf — is centered as one, the
        // way the tagline alone was: a card with everything pushed to the
        // top reads as content that failed to load.
        let mut rows = self.wallet_files.len() as u16;
        if rows > 0 {
            // Heading plus names, and the mark must still fit.
            rows =
                rows.min(max_h.saturating_sub(logo_h + gap_after_logo + 3 + node_h + shelf_head));
        }
        let content =
            logo_h + gap_after_logo + 2 + node_h + if rows > 0 { 1 + shelf_head + rows } else { 0 };
        // A card taller than its content is a frame around a hole: fit it
        // to the block, with one row of air above and below.
        let h = (content + 4).min(max_h);
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card_with_version(
            f,
            card_area,
            "xmrtui",
            concat!("v", env!("CARGO_PKG_VERSION")),
        );
        let pad = inner.height.saturating_sub(content) / 2;
        let mut y = inner.y + pad;
        if show_logo {
            let mark_w = LOGO_SM_W.min(inner.width);
            self.draw_mark(
                f,
                Rect::new(
                    inner.x + inner.width.saturating_sub(mark_w) / 2,
                    y,
                    mark_w,
                    LOGO_SM_H,
                ),
                false,
            );
            y += LOGO_SM_H + gap_after_logo;
        }
        if y < inner.bottom() {
            let lines = vec![
                Line::from(Span::styled(
                    crate::i18n::tr("your keys, your coins"),
                    theme::accent_bold(),
                )),
                Line::from(Span::styled(
                    if self.wallet_files.is_empty() {
                        crate::i18n::tr("type / to create, restore or open a wallet")
                    } else {
                        crate::i18n::tr("pick a wallet, or type / for everything else")
                    },
                    theme::muted(),
                )),
            ];
            f.render_widget(
                Paragraph::new(lines).alignment(Alignment::Center),
                Rect::new(inner.x, y, inner.width, 2.min(inner.bottom() - y)),
            );
            y += 2;
        }
        if node_h > 0 && y < inner.bottom() {
            self.draw_welcome_node(f, inner, y);
            y += 1;
        }
        if rows > 0 {
            y += 1;
        }
        self.draw_welcome_wallets(f, inner, y, rows as usize);
    }

    /// Where the app is pointed, under the tagline: the node's label, one
    /// word for its state and the tip when it has one. Muted enough to sit
    /// below the shelf in the reading order, coloured enough to be read at
    /// a glance. The whole row is the door to `/nodes`.
    fn draw_welcome_node(&self, f: &mut Frame, inner: Rect, y: u16) {
        let d = &self.daemon;
        let mut spans = Vec::new();
        if d.url.is_empty() {
            spans.push(Span::styled("○ ", theme::muted()));
            spans.push(Span::styled(
                format!("{} · {}", crate::i18n::tr("no node"), self.network_name()),
                theme::muted(),
            ));
        } else {
            let (state, st) = self.node_state();
            let glyph = match state {
                "offline" => "✗ ",
                "connected" | "synced" => "● ",
                _ => "◌ ",
            };
            let height = if d.height > 0 {
                format!(" · {}", theme::num(d.height))
            } else {
                String::new()
            };
            let (probe, probe_st) = match self.node_probe() {
                Some((text, style)) => (format!(" · {text}"), style),
                None => (String::new(), theme::muted()),
            };
            // The name gives way, not the state, the probe or the
            // command hint.
            let fixed = glyph.chars().count()
                + 3
                + state.chars().count()
                + probe.chars().count()
                + height.chars().count()
                + " · /nodes".chars().count();
            let room = (inner.width as usize).saturating_sub(fixed).max(4);
            spans.push(Span::styled(glyph, st));
            spans.push(Span::styled(
                theme::clip(&self.node_label(), room),
                theme::text(),
            ));
            spans.push(Span::styled(" · ", theme::rule()));
            spans.push(Span::styled(state.to_string(), st));
            spans.push(Span::styled(probe, probe_st));
            spans.push(Span::styled(height, theme::muted()));
        }
        // The command makes the row findable without a pointer.
        spans.push(Span::styled(" · /nodes", theme::muted()));
        f.render_widget(
            Paragraph::new(Line::from(spans)).alignment(Alignment::Center),
            Rect::new(inner.x, y, inner.width, 1),
        );
        self.hit(Rect::new(inner.x, y, inner.width, 1), Hit::NodeList);
    }

    /// The wallet shelf on the lock screen: the files that exist, with
    /// the highlight Enter opens. It is the same list `/open` fills, so
    /// picking either way shows the same password form.
    fn draw_welcome_wallets(&self, f: &mut Frame, inner: Rect, y: u16, shown: usize) {
        if shown == 0 || y >= inner.bottom() {
            return;
        }
        let n = self.wallet_files.len();
        // One wallet is the list; two or more are worth counting.
        let head_h = u16::from(n > 1);
        let room = (inner.bottom() - y).min(head_h + shown as u16);
        let sel = self.wallet_sel.min(n - 1);
        let start = sel.saturating_sub(shown - 1).min(n.saturating_sub(shown));
        // The shelf is a block, not a list pinned to the left edge: under a
        // centered mark and tagline, a left-aligned list reads as a
        // rendering bug. Its `►` column and names share one centered width.
        let room_for_name = inner.width.saturating_sub(3) as usize;
        let name_w = self
            .wallet_files
            .iter()
            .skip(start)
            .take(shown)
            .map(|name| name.chars().count().min(room_for_name))
            .max()
            .unwrap_or(0);
        let head = format!("{}  {n}", crate::i18n::tr("wallets"));
        let block_w = (2 + name_w).max(head.chars().count()) as u16;
        let block_w = block_w.min(inner.width);
        let mut lines = Vec::new();
        if n > 1 {
            lines.push(Line::from(vec![
                Span::styled(crate::i18n::tr("wallets"), theme::muted()),
                Span::styled(format!("  {n}"), theme::muted()),
            ]));
        }
        for (i, name) in self.wallet_files.iter().skip(start).take(shown).enumerate() {
            let active = start + i == sel;
            lines.push(Line::from(vec![
                Span::styled(
                    if active {
                        theme::SEL.to_string()
                    } else {
                        " ".to_string()
                    },
                    theme::accent_bold(),
                ),
                Span::raw(" "),
                Span::styled(
                    theme::clip(name, inner.width.saturating_sub(3) as usize),
                    if active {
                        theme::accent_bold()
                    } else {
                        theme::text()
                    },
                ),
            ]));
        }
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(
                inner.x + inner.width.saturating_sub(block_w) / 2,
                y,
                block_w,
                room,
            ),
        );
    }

    /// The one number the screen exists for: centered, gradient-lit, with
    /// the unlocked/environment line underneath.
    fn draw_hero(&self, f: &mut Frame, area: Rect) {
        let v = &self.view;
        let alert = self.paid_flash();
        // The border joins the blink, so a payment is visible from the
        // corner of the eye even when the amount itself is not where
        // someone is looking.
        let border = match alert {
            Some((_, true)) => theme::ok(),
            _ => theme::border(),
        };
        let card_title = if v.active_account > 0 {
            match v.account_label.as_deref() {
                Some(l) => format!(
                    "{} · #{} {l}",
                    crate::i18n::t("card.wallet"),
                    v.active_account
                ),
                None => format!("{} · #{}", crate::i18n::t("card.wallet"), v.active_account),
            }
        } else {
            crate::i18n::t("card.wallet").to_string()
        };
        let inner = card_border(f, area, &card_title, border);
        let mut lines = vec![
            Line::from(Span::styled(
                crate::i18n::t("hero.available"),
                theme::muted(),
            )),
            Line::from(balance_spans(&self.xmr(v.balance))),
        ];
        // The worth line goes entirely under stealth rather than turning
        // into `≈ ••••`: a masked fiat figure is still a claim about how
        // much is there, and the XMR line above already says "hidden".
        if let Some(worth) = v.fiat_balance.as_ref().filter(|_| !self.stealth) {
            lines.push(Line::from(Span::styled(worth.clone(), theme::muted())));
        }
        let xmr_text = format!("{} XMR", self.xmr(v.unlocked));
        // "Up to date" is a claim about the chain, not about a wallet
        // being open: without a daemon or a tip there is nothing to be
        // current with, and while blocks remain the wallet is behind.
        let (status, style) = if self.daemon.url.is_empty() {
            (crate::i18n::t("status.no_daemon"), theme::muted())
        } else if self.daemon.status == ConnStatus::Failed {
            (crate::i18n::t("status.offline"), theme::err())
        } else if v.tip == 0 {
            (crate::i18n::t("status.connecting"), theme::muted())
        } else if v.partial {
            (crate::i18n::tr("partial scan"), theme::accent_soft())
        } else if v.loaded && v.scanned > v.tip && self.tip_fresh() {
            (crate::i18n::t("status.up_to_date"), theme::ok())
        } else if v.loaded && v.scanned > v.tip {
            // Scanned past a tip that is no longer recent: the head may
            // have moved, so "up to date" would be a guess and "syncing"
            // a lie — nothing is scanning.
            (crate::i18n::tr("checking tip"), theme::accent_soft())
        } else {
            (crate::i18n::t("status.syncing"), theme::accent_soft())
        };
        // Where the daemon traffic goes. An onion URL is the one case the
        // route is not obvious from the URL alone.
        let tor_seg = (self.tor != tor::Mode::Off).then(|| {
            if tor::is_onion(&self.daemon.url) {
                (crate::i18n::tr("via tor"), theme::ok())
            } else if self.tor == tor::Mode::Only {
                (crate::i18n::tr("tor only"), theme::accent_soft())
            } else {
                (crate::i18n::tr("tor on"), theme::muted())
            }
        });
        // The node sits between the network and the state, but only when
        // the whole line still fits: `up to date` is the part that must
        // never be the one clipped off. Each separator is `  ·  `.
        let sep = "  ·  ";
        let mut used = "unlocked ".chars().count()
            + xmr_text.chars().count()
            + sep.chars().count()
            + self.network_name().chars().count()
            + sep.chars().count()
            + status.chars().count();
        if let Some((text, _)) = tor_seg {
            used += sep.chars().count() + text.chars().count();
        }
        let node = self.node_short_label();
        let show_node = !node.is_empty()
            && used + sep.chars().count() + node.chars().count() <= inner.width as usize;
        let mut sub = vec![
            Span::styled(crate::i18n::t("hero.unlocked"), theme::muted()),
            Span::styled(xmr_text, theme::text()),
            Span::styled(sep, theme::rule()),
            Span::styled(self.network_name(), theme::accent_soft()),
        ];
        if show_node {
            sub.push(Span::styled(sep, theme::rule()));
            sub.push(Span::styled(node, theme::muted()));
        }
        sub.push(Span::styled(sep, theme::rule()));
        sub.push(Span::styled(status, style));
        if let Some((text, style)) = tor_seg {
            sub.push(Span::styled(sep, theme::rule()));
            sub.push(Span::styled(text, style));
        }
        lines.push(Line::from(sub));
        if let Some((amount, bright)) = alert {
            // The line keeps its place for the whole flash and only its
            // colour changes: a line that came and went at 6Hz would be
            // unreadable, and it would re-flow the block around it.
            lines.push(Line::from(Span::styled(
                crate::trf!("+{} XMR received", self.xmr(amount)),
                if bright { theme::ok() } else { theme::muted() },
            )));
        }
        if v.partial {
            lines.push(Line::from(Span::styled(
                crate::i18n::tr("balance provisional — backfilling older history"),
                theme::muted(),
            )));
        }
        let syncing_bar =
            v.tip > 0 && v.scanned <= v.tip && inner.height >= (lines.len() as u16 + 2);
        let spark_data = if !syncing_bar
            && !self.stealth
            && v.history.len() >= 2
            && inner.height >= (lines.len() as u16 + 2)
        {
            let mut running: i128 = 0;
            let mut pts: Vec<u64> = v
                .history
                .iter()
                .rev()
                .map(|h| {
                    if h.kind == '+' {
                        running = running.saturating_add(h.amount as i128);
                    } else {
                        running = running.saturating_sub(h.amount as i128);
                    }
                    running.max(0) as u64
                })
                .collect();
            if pts.len() > 32 {
                pts = pts.split_off(pts.len() - 32);
            }
            Some(pts)
        } else {
            None
        };
        let extra_row = u16::from(syncing_bar || spark_data.is_some());
        let total_h = (lines.len() as u16 + extra_row).min(inner.height);
        let y = inner.y + inner.height.saturating_sub(total_h) / 2;
        let text_h = (lines.len() as u16).min(total_h);
        f.render_widget(
            Paragraph::new(lines).alignment(Alignment::Center),
            Rect::new(inner.x, y, inner.width, text_h),
        );
        if syncing_bar && y + text_h < inner.y + inner.height {
            let ratio = (v.scanned as f64 / v.tip as f64).clamp(0.0, 1.0);
            let gauge_w = inner.width.min(44);
            let gauge_x = inner.x + inner.width.saturating_sub(gauge_w) / 2;
            let label = format!("{:>3.0}%", ratio * 100.0);
            let gauge = LineGauge::default()
                .filled_style(Style::default().fg(theme::palette().accent))
                .unfilled_style(Style::default().fg(theme::palette().surface))
                .filled_symbol(symbols::line::THICK.horizontal)
                .unfilled_symbol(symbols::line::THICK.horizontal)
                .label(Span::styled(label, theme::accent_soft()))
                .ratio(ratio);
            f.render_widget(gauge, Rect::new(gauge_x, y + text_h, gauge_w, 1));
        } else if let Some(pts) = spark_data {
            if y + text_h < inner.y + inner.height {
                let spark_w = (pts.len() as u16).min(inner.width.min(36));
                let spark_x = inner.x + inner.width.saturating_sub(spark_w) / 2;
                let spark = Sparkline::default()
                    .data(&pts)
                    .style(Style::default().fg(theme::palette().accent_soft));
                f.render_widget(spark, Rect::new(spark_x, y + text_h, spark_w, 1));
            }
        }
    }

    fn draw_address_card(&self, f: &mut Frame, area: Rect) {
        let inner = card(f, area, crate::i18n::t("card.address"));
        if self.view.address.is_empty() {
            f.render_widget(
                Paragraph::new(Line::styled(
                    crate::i18n::tr("no address yet"),
                    theme::muted(),
                )),
                inner,
            );
            return;
        }
        let addr = self.addr(&self.view.address);
        let w = inner.width.max(8) as usize;
        let chars: Vec<char> = addr.chars().collect();
        let mut lines: Vec<Line> = chars
            .chunks(w)
            .take(inner.height.saturating_sub(1) as usize)
            .map(|c| Line::styled(c.iter().collect::<String>(), theme::text()))
            .collect();
        lines.push(Line::from(vec![
            Span::styled(crate::i18n::tr("c copy"), theme::accent_bold()),
            Span::styled(
                format!(" · /receive {}", crate::i18n::tr("QR")),
                theme::muted(),
            ),
        ]));
        f.render_widget(Paragraph::new(lines), inner);
    }

    fn draw_activity_card(&self, f: &mut Frame, area: Rect) {
        let v = &self.view;
        let title = match &self.hist_filter {
            // A filter hides rows, so the card says how many: a list that
            // silently shrank is how a payment looks lost.
            Some(q) => format!(
                "{} · {} of {} · {}",
                crate::i18n::tr("Recent activity"),
                v.history.len(),
                v.history_total,
                theme::clip(q, 18)
            ),
            None => format!(
                "{} · {}",
                crate::i18n::tr("Recent activity"),
                v.history.len()
            ),
        };
        let inner = card(f, area, &title);
        if inner.height == 0 {
            return;
        }
        if v.history.is_empty() {
            f.render_widget(
                Paragraph::new(Line::styled(
                    if self.hist_filter.is_some() {
                        crate::i18n::tr("nothing matches — esc clears the filter")
                    } else if v.loaded {
                        crate::i18n::tr("no transactions yet")
                    } else {
                        crate::i18n::tr("waiting for the wallet to open")
                    },
                    theme::muted(),
                )),
                inner,
            );
            return;
        }
        // Amount and date are the columns that always fit; the hash
        // takes what is left so a narrow card never shreds the numbers.
        // Height lives in the detail view: a date is what a list of
        // payments is scanned for.
        // The date gives way to nothing: a squeezed table would cut it
        // to `11-14 22`, which reads like a time without one. The hash
        // goes first instead — it confirms a row already picked.
        let compact = inner.width < 56;
        // A quote is only shown where there is width for it: in the narrow
        // card the hash already goes, and a clipped `CA$1,2…` would be a
        // number that cannot be read. The column comes from the same quote
        // as the title and the hero, so every figure on screen agrees.
        // Stealth drops the fiat column rather than masking it: a bullet
        // where a dollar figure was still tells a passer-by which rows are
        // big, and the hash it replaces is public chain data anyway.
        let fiat = !compact && !self.stealth && v.history.iter().any(|h| h.fiat.is_some());
        let amount_w: usize = if compact { 11 } else { 13 };
        let amount_col = Constraint::Length(amount_w as u16);
        // Every sortable header carries an arrow, so the row reads as a
        // set of buttons before anything is clicked; the column in use
        // carries a single arrow in the accent colour instead of the
        // double one, and its direction is visible without a status line.
        let mark = |key: HistSort| -> (&'static str, Style) {
            if self.hist_sort == key {
                (if self.hist_desc { "↓" } else { "↑" }, theme::accent_bold())
            } else {
                ("↕", theme::muted())
            }
        };
        let head = |label: &str, key: HistSort| -> Cell<'static> {
            let (arrow, style) = mark(key);
            Cell::from(Span::styled(format!("{label}{arrow}"), style))
        };
        let (widths, header) = if compact {
            (
                vec![
                    Constraint::Length(2),
                    amount_col,
                    Constraint::Length(11),
                    Constraint::Length(8),
                ],
                Row::new(vec![
                    // `±` is plus/minus: the glyph column already says in
                    // or out, so its header is the direction sort.
                    head("±", HistSort::Direction),
                    Cell::from(format!(
                        "{:>amount_w$}",
                        format!("{}{}", crate::i18n::tr("amount"), mark(HistSort::Amount).0),
                        amount_w = amount_w
                    ))
                    .style(mark(HistSort::Amount).1),
                    head(crate::i18n::tr("date"), HistSort::Date),
                    head(crate::i18n::tr("address"), HistSort::Address),
                ]),
            )
        } else {
            (
                vec![
                    Constraint::Length(2),
                    amount_col,
                    Constraint::Length(11),
                    Constraint::Length(8),
                    Constraint::Min(8),
                ],
                Row::new(vec![
                    head("±", HistSort::Direction),
                    Cell::from(format!(
                        "{:>amount_w$}",
                        format!(
                            "{}{}",
                            crate::i18n::tr("amount XMR"),
                            mark(HistSort::Amount).0
                        ),
                        amount_w = amount_w
                    ))
                    .style(mark(HistSort::Amount).1),
                    head(crate::i18n::tr("date"), HistSort::Date),
                    head(crate::i18n::tr("address"), HistSort::Address),
                    // The hash gives way to the fiat figure: a clipped hash
                    // confirms a row already picked, while the worth of a
                    // payment is what a list is scanned for. The full hash
                    // is in the detail view and behind `c`.
                    if fiat {
                        head(crate::i18n::tr("fiat"), HistSort::Fiat)
                    } else {
                        Cell::from(crate::i18n::tr("hash"))
                    },
                ]),
            )
        };
        let header = header.style(theme::muted());
        let items: Vec<Row> = v
            .history
            .iter()
            .map(|h| {
                let incoming = h.kind == '+';
                // The row the payment alert is about blinks with the hero,
                // so the amount can be found where the payment is instead
                // of only in the card at the top.
                let blink = match self.paid_flash() {
                    Some((_, bright)) if self.paid_row.as_deref() == Some(h.tx_hash.as_str()) => {
                        Some(bright)
                    }
                    _ => None,
                };
                let mark_style = match blink {
                    Some(true) => theme::ok(),
                    Some(false) => theme::accent_soft(),
                    None => theme::text(),
                };
                let (glyph, gstyle) = if incoming {
                    (theme::IN, theme::ok())
                } else {
                    (theme::OUT, theme::muted())
                };
                // A payment that landed on a subaddress the CLI handed
                // out is the one worth spotting, so it is the one that
                // gets colour; `main` stays quiet but always says so.
                let (addr, addr_style) = if self.stealth {
                    (HIDDEN.to_string(), theme::muted())
                } else if h.subaddress.is_some() {
                    (h.sub_label(), theme::accent())
                } else {
                    (h.sub_label(), theme::muted())
                };
                let mut cells = vec![
                    Cell::from(Span::styled(glyph, gstyle)),
                    Cell::from(Span::styled(
                        format!("{:>amount_w$}", self.xmr(h.amount)),
                        mark_style,
                    )),
                    Cell::from(if h.pending() {
                        Span::styled(crate::i18n::tr("pending"), theme::accent_soft())
                    } else if blink.is_some() {
                        Span::styled(history_date(h.time), mark_style)
                    } else {
                        Span::styled(history_date(h.time), theme::muted())
                    }),
                    Cell::from(Span::styled(addr, addr_style)),
                ];
                if !compact {
                    if fiat {
                        match &h.fiat {
                            Some(v) => cells.push(Cell::from(Span::styled(v.as_str(), mark_style))),
                            // No price for that block: blank, never zero.
                            None => cells.push(Cell::from("")),
                        }
                    } else {
                        cells.push(Cell::from(theme::clip(&h.tx_hash, 18)));
                    }
                }
                Row::new(cells).style(theme::text())
            })
            .collect();
        let mut table = Table::new(items, widths)
            .column_spacing(2)
            .highlight_symbol(Span::styled(
                format!("{} ", theme::SEL),
                theme::accent_bold(),
            ))
            .row_highlight_style(
                Style::default()
                    .bg(theme::palette().surface)
                    .add_modifier(Modifier::BOLD),
            );
        // A short card spends its last two rows on the header and shows
        // no transactions at all. Rows are the point; labels are not.
        if inner.height >= 3 {
            table = table.header(header);
        }
        let mut state = TableState::default();
        state.select(Some(self.hist_sel));
        f.render_stateful_widget(table, inner, &mut state);
        render_scrollbar(f, inner, self.view.history.len(), self.hist_sel);

        // Targets come from what was actually drawn: the header sits on
        // the first row when there is room for it, and a click on a body
        // row maps through the offset the table settled on, so a scrolled
        // list still answers for the row under the pointer.
        let head = u16::from(inner.height >= 3);
        if head == 1 {
            self.hit(
                Rect::new(inner.x, inner.y, 2, 1),
                Hit::HistorySort(HistSort::Direction),
            );
            let mut x = inner.x + 2 + 2; // glyph column + column spacing
            self.hit(
                Rect::new(x, inner.y, amount_w as u16, 1),
                Hit::HistorySort(HistSort::Amount),
            );
            x += amount_w as u16 + 2;
            self.hit(
                Rect::new(x, inner.y, 11, 1),
                Hit::HistorySort(HistSort::Date),
            );
            x += 11 + 2;
            self.hit(
                Rect::new(x, inner.y, 8, 1),
                Hit::HistorySort(HistSort::Address),
            );
            if fiat {
                // The last column is whatever width is left, so its click
                // target runs to the edge of the card.
                x += 8 + 2;
                self.hit(
                    Rect::new(x, inner.y, inner.width.saturating_sub(x - inner.x), 1),
                    Hit::HistorySort(HistSort::Fiat),
                );
            }
        }
        let offset = state.offset();
        let visible = inner.height.saturating_sub(head) as usize;
        for r in 0..visible {
            let i = offset + r;
            if i >= v.history.len() {
                break;
            }
            self.hit(
                Rect::new(inner.x, inner.y + head + r as u16, inner.width, 1),
                Hit::HistoryRow(i),
            );
        }
    }

    fn draw_debug(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let d = &self.daemon;
        let area = card(f, area, crate::i18n::tr("debug"));
        let mut head = Form::new(area);
        head.kv(
            crate::i18n::tr("daemon"),
            if d.url.is_empty() {
                "not connected"
            } else {
                d.url.as_str()
            },
            theme::text(),
        );
        head.kv(
            crate::i18n::tr("chain"),
            &format!(
                "{} {}  {} {}  {}",
                crate::i18n::tr("tip"),
                theme::num(d.height),
                crate::i18n::tr("scanned"),
                theme::num(d.scanned),
                if d.status == ConnStatus::Failed {
                    crate::i18n::tr("offline")
                } else if d.tip_stale {
                    crate::i18n::tr("tip stale — head not confirmed")
                } else if d.synced {
                    crate::i18n::tr("synced")
                } else if d.partial {
                    crate::i18n::tr("backfilling (balance provisional)")
                } else {
                    crate::i18n::tr("syncing")
                }
            ),
            theme::muted(),
        );
        head.kv(
            crate::i18n::tr("batch"),
            if d.stats.is_empty() {
                "—"
            } else {
                d.stats.as_str()
            },
            theme::muted(),
        );
        head.kv(
            crate::i18n::tr("wallet"),
            if self.unlocked {
                crate::i18n::tr("open")
            } else {
                crate::i18n::tr("locked")
            },
            if self.unlocked {
                theme::ok()
            } else {
                theme::muted()
            },
        );
        head.kv(
            crate::i18n::tr("network"),
            self.network_name(),
            theme::accent_bold(),
        );
        let (lines, _) = head.finish();
        let head_h = (lines.len() as u16).min(area.height);
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(area.x, area.y, area.width, head_h),
        );
        let log_area = Rect::new(
            area.x,
            area.y + head_h,
            area.width,
            area.height.saturating_sub(head_h),
        );
        if log_area.height == 0 {
            return None;
        }
        if self.stealth {
            f.render_widget(
                Paragraph::new(Line::styled("  log hidden in stealth mode", theme::muted())),
                Rect::new(log_area.x, log_area.y, log_area.width, 1),
            );
            return None;
        }
        let shown = log_area.height as usize;
        let end = self.log.len().saturating_sub(self.log_scroll);
        let start = end.saturating_sub(shown);
        for (i, line) in self.log.iter().skip(start).take(end - start).enumerate() {
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(format!("  {} ", line.at), theme::muted()),
                    Span::styled(line.sev.glyph(), line.sev.style()),
                    Span::styled(format!(" {}", line.text), line.sev.style()),
                ])),
                Rect::new(log_area.x, log_area.y + i as u16, log_area.width, 1),
            );
        }
        None
    }

    // -- unlock ----------------------------------------------------------

    fn draw_mark(&self, f: &mut Frame, area: Rect, large: bool) {
        // Exact encode size. Halfblocks do not scale.
        let (w, h, proto) = if large {
            (LOGO_W, LOGO_H, &self.logo)
        } else {
            (LOGO_SM_W, LOGO_SM_H, &self.logo_sm)
        };
        let la = Rect::new(area.x, area.y, area.width.min(w), area.height.min(h));
        match proto {
            // halfblocks, picked at startup
            Some(proto) => {
                f.render_widget(proto, la);
            }
            None => {
                let lines: Vec<Line> = ASCII_LOGO
                    .iter()
                    .map(|l| Line::styled(format!("  {l}"), theme::accent()))
                    .collect();
                f.render_widget(Paragraph::new(lines), la);
            }
        }
    }

    fn draw_unlock(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        // One centered card, capped at a comfortable reading width. The
        // logo is a right-hand column and only when there is room: the
        // form is the thing that must never be clipped.
        let w = area.width.min(100);
        // Two border columns and the card's two-column pad either side.
        let inner_w = w.saturating_sub(6);
        // The mark, the pad either side of it and the rule between the
        // columns: a gap alone still let the artwork sit on the fields.
        let logo_w = if inner_w >= 86 { LOGO_SM_W + 3 } else { 0 };
        let form_w = inner_w.saturating_sub(logo_w);
        // Build the form at an origin we do not draw at yet, so its
        // height can decide the card's: a fixed 24-row box stranded the
        // fields at the top of a mostly empty card. `translate` moves the
        // cursor to wherever the card lands.
        let mut form = Form::new(Rect::new(0, 0, form_w, 1));
        form.set_focus(self.focus);
        form.kv("network", self.network_name(), theme::accent_bold());
        form.blank();
        form.field("name", Focus::UName, &self.u_name, false);
        // The password belongs with the name, not under the shelf: both
        // are inputs, the list only chooses which file they open. Leaving
        // it below the list stranded it between two blocks of air.
        form.field("password", Focus::UPassword, &self.u_password, true);
        if self.unlock_mode == UnlockMode::Create && passphrase_supported() {
            form.field("passphrase", Focus::UPassphrase, &self.u_passphrase, true);
        }
        if self.unlock_mode == UnlockMode::Restore {
            // Live word count: catches truncated pastes before unlock.
            let n = self.u_seed.split_whitespace().count();
            let label = if n > 0 {
                format!("seed {n} words")
            } else {
                "seed 24 or 25 words".to_string()
            };
            form.field_wrapped(&label, Focus::USeed, &self.u_seed);
            if passphrase_supported() {
                form.field("passphrase", Focus::UPassphrase, &self.u_passphrase, true);
            }
            form.field("restore height", Focus::UHeight, &self.u_height, false);
        }
        if self.unlock_mode == UnlockMode::Open {
            // Below the fields it fills: the highlighted file is *what*
            // the name and password above are for.
            self.draw_wallet_picker(&mut form);
        } else {
            form.field("daemon", Focus::UDaemon, &self.u_daemon, false);
        }
        // A hairline separates the form from the dead reckoning below it:
        // the node row is state the app already has, not something to
        // fill in.
        form.blank();
        form.hairline();
        self.draw_node_row(&mut form);
        // Where that row lands in the form, so it can be a door once the
        // card has been placed: the form is built at a placeholder
        // origin and moved later.
        let node_row = form.height().saturating_sub(1);
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        form.hint(match self.unlock_mode {
            UnlockMode::Create if passphrase_supported() => {
                "enter creates a wallet — words plus passphrase are the backup"
            }
            UnlockMode::Create => "enter creates a new wallet — you will be shown its 25 words",
            UnlockMode::Restore if passphrase_supported() => {
                "enter restores · passphrase if the seed uses one · height / date / txid"
            }
            UnlockMode::Restore => {
                "enter restores · ctrl+v pastes 24/25 words · height / date / txid"
            }
            UnlockMode::Open => "↑↓ pick a file · enter opens it with your password · / command",
        });
        let content = form.height();
        // The mark's column needs its ten rows even when the fields are
        // fewer (a create form is eight): a clipped mark is worse than a
        // card with a row of air either side.
        let floor = if logo_w > 0 { LOGO_SM_H + 4 } else { 0 };
        let h = (content + 2).max(floor).min(area.height.min(24));
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let title = match self.unlock_mode {
            UnlockMode::Create => "create wallet",
            UnlockMode::Restore => "restore wallet",
            UnlockMode::Open => "open wallet",
        };
        let inner = card(f, card_area, title);
        let pad = inner.height.saturating_sub(content) / 2;
        form.translate(inner.x, inner.y + pad);
        let (lines, cursor) = form.finish();
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(
                inner.x,
                inner.y + pad,
                form_w,
                inner.height.saturating_sub(pad),
            ),
        );
        // A click on the node row opens the list its `/nodes` hint names:
        // the pointer takes the same path as the command.
        let node_y = inner.y + pad + node_row;
        if node_y < inner.bottom() {
            self.hit(Rect::new(inner.x, node_y, form_w, 1), Hit::NodeList);
        }
        if logo_w > 0 {
            // A hairline between the two columns, so the mark reads as a
            // companion to the form rather than a texture over it.
            let rule: Vec<Line> = (0..inner.height)
                .map(|_| Line::from(Span::styled("│", theme::rule())))
                .collect();
            f.render_widget(
                Paragraph::new(rule),
                Rect::new(inner.x + form_w + 1, inner.y, 1, inner.height),
            );
            let pad = inner.height.saturating_sub(LOGO_SM_H) / 2;
            let x = inner.x + inner.width.saturating_sub(LOGO_SM_W);
            self.draw_mark(
                f,
                Rect::new(x, inner.y + pad, LOGO_SM_W, inner.height - pad),
                false,
            );
        }
        cursor
    }

    /// The node the app is dialling, and what it says about itself. The
    /// locked screen is not cut off from the chain — the title's price
    /// and height are live — so the row answers "which one is it, and is
    /// it alive" rather than listing the nodes that could be picked:
    /// that list is a command away, and its name sits at the row's end.
    fn draw_node_row(&self, form: &mut Form) {
        const CMD: &str = "/nodes";
        let d = &self.daemon;
        let field_w = (form.w as usize)
            .saturating_sub(VALUE_X as usize)
            .saturating_sub(CMD.chars().count() + 3)
            .max(4);
        let mut spans = form.lead();
        spans.push(form.label(crate::i18n::tr("node")));
        if d.url.is_empty() {
            let text = format!(
                "{} · {}",
                crate::i18n::tr("not connected"),
                self.network_name()
            );
            spans.push(Span::styled(theme::clip(&text, field_w), theme::muted()));
        } else {
            let (state, st) = self.node_state();
            let height = if d.height > 0 {
                format!(" · {}", theme::num(d.height))
            } else {
                String::new()
            };
            let (probe, probe_st) = match self.node_probe() {
                Some((text, style)) => (format!(" · {text}"), style),
                None => (String::new(), theme::muted()),
            };
            // The name gives way first: the state, the probe and the
            // height are the reason the row is here.
            let room = field_w
                .saturating_sub(
                    3 + state.chars().count() + probe.chars().count() + height.chars().count(),
                )
                .max(4);
            spans.push(Span::styled(
                theme::clip(&self.node_label(), room),
                theme::text(),
            ));
            spans.push(Span::styled(" · ", theme::rule()));
            spans.push(Span::styled(state.to_string(), st));
            spans.push(Span::styled(probe, probe_st));
            spans.push(Span::styled(height, theme::muted()));
        }
        let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
        let pad = (form.w as usize).saturating_sub(used + CMD.chars().count() + 1);
        spans.push(Span::raw(" ".repeat(pad)));
        spans.push(Span::styled(CMD.to_string(), theme::muted()));
        form.rows(spans);
    }

    /// The node the app is talking to, as the picker would name it; a
    /// host typed by hand has no label, so its URL stands in.
    fn node_label(&self) -> String {
        let d = &self.daemon;
        nodes::for_network_idx(self.network_idx)
            .iter()
            .find(|r| r.url() == d.url)
            .map(|r| r.label.to_string())
            .unwrap_or_else(|| d.url.clone())
    }

    /// The node in one short word for the chrome.
    ///
    /// The local child shares its default RPC URL with the catalogue's
    /// `localhost` row, so a running child is what makes this `local`;
    /// without one, a hand-entered loopback URL stays `localhost`.
    /// Anything not in the catalogue keeps its host, clipped so a long
    /// onion cannot crowd out `tip` and `scanned`.
    fn node_short_label(&self) -> String {
        let d = &self.daemon;
        if d.url.is_empty() {
            return String::new();
        }
        if self.local_running && d.url == local::rpc_url(self.network_name()) {
            return "local".to_string();
        }
        if let Some(row) = nodes::for_network_idx(self.network_idx)
            .iter()
            .find(|r| r.url() == d.url)
        {
            return row.label.to_string();
        }
        let host = d
            .url
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .trim_end_matches('/');
        theme::clip(host, 24)
    }

    /// The measured round trip for the node in use, from the last `r`
    /// test in the node list. A failed probe has no number to offer, and
    /// a probe for another node is that node's speed, not this one's. A
    /// second-long dial is called out: that is the one number that says
    /// a node is slow before a wallet has to live with it.
    fn node_probe(&self) -> Option<(String, Style)> {
        let d = &self.daemon;
        self.node_health
            .iter()
            .find(|h| h.url == d.url && h.error.is_empty())
            .map(|h| {
                (
                    ms_text(h.ms),
                    if h.ms >= 1_000 {
                        theme::accent_soft()
                    } else {
                        theme::muted()
                    },
                )
            })
    }

    /// One word for what the daemon is doing, coloured by whether that
    /// is good news. `connected` is the locked screen's word for a tip
    /// with no wallet behind it: nothing is syncing yet.
    fn node_state(&self) -> (&'static str, Style) {
        let d = &self.daemon;
        if d.status == ConnStatus::Failed {
            (crate::i18n::tr("offline"), theme::err())
        } else if d.status != ConnStatus::Ready {
            (crate::i18n::tr("connecting"), theme::accent_soft())
        } else if d.tip_stale {
            (crate::i18n::tr("tip stale"), theme::accent_soft())
        } else if !self.unlocked {
            (crate::i18n::tr("connected"), theme::ok())
        } else if d.synced {
            (crate::i18n::tr("synced"), theme::ok())
        } else {
            (crate::i18n::tr("syncing"), theme::accent_soft())
        }
    }

    /// The `/request` (and `a`) card: the amount, the address it is for,
    /// and the QR all three produce, previewed live from what has been
    /// typed. A box rather than a command line, because the number and
    /// the picture are the same decision.
    fn draw_request(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(card_state) = &self.request_card else {
            return None;
        };
        let quote = self.send_quote_for(&card_state.amount);
        let amount = Self::parse_send_amount(&card_state.amount, quote)
            .ok()
            .filter(|p| *p > 0);
        // The code the Enter key would hand out, so the preview cannot
        // disagree with the pane behind it.
        let payload = wallet::payment_uri(&self.shown_address(), amount);
        // What the card can hold inside its border. The code is fitted to
        // that first, so a 25-row window gets the trimmed code rather than
        // no code at all — and the caption is only drawn when there is a
        // spare row for it.
        let budget = area.height.saturating_sub(2);
        let rows = if self.stealth || amount.is_none() {
            None
        } else {
            qr_rows_fitted(&payload, budget)
        };
        let caption = rows.as_ref().is_some_and(|r| r.len() < budget as usize);
        let qr_cols = rows.as_ref().map(|r| qr_width(r)).unwrap_or(0);
        // Wide enough for the code, a caption, and a column that can hold
        // the whole address (95 characters in readable chunks); the same
        // height as the code, so nothing is clipped to fit.
        let w = area.width.min(qr_cols.saturating_add(51).max(60));
        let h = area.height.min(
            rows.as_ref()
                .map(|r| r.len() as u16 + if caption { 3 } else { 2 })
                .unwrap_or(0)
                .max(16),
        );
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, card_area, crate::i18n::tr("request"));
        let (text_rect, qr_rect) = if qr_cols > 0 && inner.width >= qr_cols + 24 {
            let c = Layout::horizontal([
                Constraint::Min(0),
                Constraint::Length(2),
                Constraint::Length(qr_cols),
            ])
            .split(inner);
            (c[0], Some(c[2]))
        } else {
            (inner, None)
        };
        let mut form = Form::new(text_rect);
        // The number first: it is what the card is for and what the
        // keyboard is editing. Green because it is money, the same tint
        // the pane gives a request, and only once it parses — a half-typed
        // `0.2` is not an amount yet.
        form.set_focus(self.focus);
        form.field(
            crate::i18n::tr("amount"),
            Focus::ReqAmount,
            &card_state.amount,
            false,
        );
        match amount {
            Some(p) => form.kv(
                crate::i18n::tr("asks for"),
                &format!("{} XMR", self.xmr(p)),
                theme::ok(),
            ),
            None if card_state.amount.trim().is_empty() => {
                form.dim(crate::i18n::tr("empty clears the request"))
            }
            None if price::detect_currency(&card_state.amount)
                .is_some_and(|ccy| quote.is_none_or(|p| !p.currency.eq_ignore_ascii_case(ccy))) =>
            {
                let ccy = price::detect_currency(&card_state.amount)
                    .unwrap_or("usd")
                    .to_uppercase();
                form.dim(&format!("fetching XMR/{ccy} price…"));
            }
            None => form.dim(crate::i18n::tr("not an amount yet")),
        }
        if qr_rect.is_none() && amount.is_some() {
            form.dim(crate::i18n::tr("no room for the QR in this window"));
        }
        form.hairline();
        // The address itself, not just its name: this is the string the
        // payer compares against and the code encodes. Chunked rather
        // than wrapped, like the receive pane, so the pieces line up.
        form.heading(&self.receive_label());
        let shown = self.shown_address();
        let addr = self.addr(&shown);
        if addr.is_empty() {
            form.dim(crate::i18n::tr("no address yet"));
        } else {
            let w = ((text_rect.width as usize).saturating_sub(VALUE_X as usize)).clamp(8, 40);
            for chunk in char_chunks(&addr, w) {
                form.value(&chunk, theme::text());
            }
        }
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        // Two short lines rather than one that gets clipped: the column
        // beside the code is about 40 wide, and narrower still once the
        // card has to share a small terminal with the code.
        if text_rect.width >= 36 {
            form.keys(&[
                ("enter", crate::i18n::tr("sets it")),
                ("esc", crate::i18n::tr("cancels")),
            ]);
            form.keys(&[("↑↓", crate::i18n::tr("picks the address"))]);
        } else {
            form.keys(&[
                ("enter", crate::i18n::tr("set")),
                ("esc", crate::i18n::tr("cancel")),
            ]);
            form.keys(&[("↑↓", crate::i18n::tr("address"))]);
        }
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), text_rect);
        if let Some(qa) = qr_rect {
            if let Some(rows) = rows {
                // A caption so the code reads as the thing to scan, not
                // decoration: the card has no second border to label. It
                // is the first thing to go when a short window needs the
                // row for the code itself.
                let code = if caption {
                    let parts =
                        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(qa);
                    f.render_widget(
                        Paragraph::new(Line::styled(
                            crate::i18n::tr("scan to pay"),
                            theme::accent_soft(),
                        )),
                        parts[0],
                    );
                    parts[1]
                } else {
                    qa
                };
                if rows.len() > code.height as usize {
                    let mut short = Form::new(code);
                    short.dim(crate::i18n::tr("no room for the QR"));
                    short.dim(&crate::trf!("{} rows, {} needed", code.height, rows.len()));
                    let (lines, _) = short.finish();
                    f.render_widget(Paragraph::new(lines), code);
                } else {
                    self.draw_qr(f, &rows, code);
                }
            }
        }
        cursor
    }

    /// `a` in the Nodes card: a custom host plus an optional login. The
    /// URL field is the entry; username and password may stay blank for an
    /// open node, and a password needs a username.
    fn draw_add_node(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(card_state) = &self.add_node else {
            return None;
        };
        let w = area.width.min(72);
        let h = area
            .height
            .min(if self.note_get().is_some() { 11 } else { 9 });
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, card_area, crate::i18n::tr("add node"));
        let mut form = Form::new(inner);
        form.set_focus(self.focus);
        form.field(
            crate::i18n::tr("host / url"),
            Focus::AddNodeUrl,
            &card_state.url,
            false,
        );
        form.field(
            crate::i18n::tr("username"),
            Focus::AddNodeUser,
            &card_state.user,
            false,
        );
        form.field(
            crate::i18n::tr("password"),
            Focus::AddNodePass,
            &card_state.password,
            true,
        );
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        form.hint(crate::i18n::tr(
            "login is optional — enter connects · esc cancels",
        ));
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cursor
    }

    /// `/donate`: the project's address and the QR a phone can scan.
    /// The amount is editable (XMR or fiat), `esc` leaves it and `^c`
    /// copies the address.
    fn draw_donate(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(card_state) = &self.donate_card else {
            return None;
        };
        let quote = self.send_quote_for(&card_state.amount);
        let amount = Self::parse_send_amount(&card_state.amount, quote)
            .ok()
            .filter(|p| *p > 0);
        // The same link Enter would pay, so a phone scanning the card and
        // a wallet sending from this screen ask for the same thing.
        let payload = wallet::payment_uri(DONATE_ADDRESS, amount);
        // A 95-character address is a ~41x21 code. A short window gets
        // the code without its quiet zone rather than none at all; one
        // that still does not fit is left out instead of clipped, because
        // half a QR looks like one and cannot be scanned.
        let budget = area.height.saturating_sub(2);
        let rows = qr_rows_fitted(&payload, budget);
        let qr_cols = rows.as_ref().map(|r| qr_width(r)).unwrap_or(0);
        let w = area.width.min(qr_cols.saturating_add(51).max(60));
        let h = area.height.min(
            rows.as_ref()
                .map(|r| r.len() as u16 + 2)
                .unwrap_or(0)
                .max(12),
        );
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, card_area, crate::i18n::tr("donate"));
        let (text_rect, qr_rect) = if qr_cols > 0 && inner.width >= qr_cols + 24 {
            let c = Layout::horizontal([
                Constraint::Min(0),
                Constraint::Length(2),
                Constraint::Length(qr_cols),
            ])
            .split(inner);
            (c[0], Some(c[2]))
        } else {
            (inner, None)
        };
        let mut form = Form::new(text_rect);
        // The amount first: it is what the keyboard edits and what Enter
        // reviews. The address under it is fixed, not a field.
        form.set_focus(self.focus);
        form.field(
            crate::i18n::tr("amount"),
            Focus::DonateAmount,
            &card_state.amount,
            false,
        );
        match amount {
            Some(p) => form.kv(
                crate::i18n::tr("tips"),
                &format!("{} XMR", wallet::format_xmr_short(p)),
                theme::ok(),
            ),
            None if card_state.amount.trim().is_empty() => {
                form.dim(crate::i18n::tr("type an amount in XMR or fiat"))
            }
            None if price::detect_currency(&card_state.amount)
                .is_some_and(|ccy| quote.is_none_or(|p| !p.currency.eq_ignore_ascii_case(ccy))) =>
            {
                let ccy = price::detect_currency(&card_state.amount)
                    .unwrap_or("usd")
                    .to_uppercase();
                form.dim(&format!("fetching XMR/{ccy} price…"));
            }
            None => form.dim(crate::i18n::tr("not an amount yet")),
        }
        form.kv(crate::i18n::tr("network"), "mainnet", theme::muted());
        form.dim(crate::i18n::tr("a tip keeps the app free"));
        form.hairline();
        form.heading(DONATE_ALIAS);
        // Chunked like the receive pane: an address is copied and
        // compared in pieces, not read as one 95-character line.
        let cw = ((text_rect.width as usize).saturating_sub(VALUE_X as usize)).clamp(8, 40);
        for chunk in char_chunks(DONATE_ADDRESS, cw) {
            form.value(&chunk, theme::text());
        }
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        form.keys(&[
            ("enter", crate::i18n::tr("review the tip")),
            ("esc", crate::i18n::tr("cancel")),
        ]);
        let copy_key = if card_state.amount.is_empty() {
            "c"
        } else {
            "^c"
        };
        form.keys(&[(copy_key, crate::i18n::tr("copy address"))]);
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), text_rect);
        if let Some((qa, rows)) = qr_rect.zip(rows.as_ref()) {
            // A caption inside the card's own border, the same way the
            // request card labels its code: a second box would cost two
            // rows out of the code on a 25-row terminal.
            let code = if rows.len() < qa.height as usize {
                let parts = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(qa);
                f.render_widget(
                    Paragraph::new(Line::styled(
                        crate::i18n::tr("scan to tip"),
                        theme::accent_soft(),
                    )),
                    parts[0],
                );
                parts[1]
            } else {
                qa
            };
            if rows.len() > code.height as usize {
                let mut short = Form::new(code);
                short.dim(crate::i18n::tr("no room for the QR here"));
                short.dim(crate::i18n::tr("^c copies the address"));
                let (lines, _) = short.finish();
                f.render_widget(Paragraph::new(lines), code);
            } else {
                self.draw_qr(f, rows, code);
            }
        }
        cursor
    }

    /// The `/password` card. Masked like the unlock form, because the
    /// point of a password is that it is not on screen.
    fn draw_password(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(pw) = &self.pw_change else {
            return None;
        };
        let w = area.width.min(64);
        let h = area.height.min(13);
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, card_area, crate::i18n::tr("change password"));
        let mut form = Form::new(inner);
        form.set_focus(self.focus);
        form.kv(
            crate::i18n::tr("network"),
            self.network_name(),
            theme::muted(),
        );
        form.blank();
        form.field("current", Focus::PwCurrent, &pw.current, true);
        form.field("new", Focus::PwNew, &pw.new, true);
        form.field("again", Focus::PwConfirm, &pw.confirm, true);
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        form.hint(crate::i18n::tr("enter re-encrypts the file · esc cancels"));
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cursor
    }

    /// Render the 25-word mnemonic as a coloured, numbered pill grid tuned to
    /// the active theme palette: each word sits in a raised surface tile with
    /// a group-coloured index badge, crisp bold word text, and a distinct
    /// checksum accent on word 25.
    fn push_seed_grid(form: &mut Form, words: &str, inner_width: u16, roomy: bool) {
        let ws: Vec<&str> = words.split_whitespace().collect();
        if ws.is_empty() {
            return;
        }
        let p = theme::palette();
        let avail = (inner_width as usize).saturating_sub(theme::GUTTER as usize);
        let per_row: usize = if avail >= 79 {
            5
        } else if avail >= 59 {
            4
        } else if avail >= 41 {
            3
        } else if avail >= 24 {
            2
        } else {
            1
        };
        let gaps = per_row.saturating_sub(1);
        let pill_w = ((avail.saturating_sub(gaps)) / per_row).max(8);
        let word_w = pill_w.saturating_sub(5).max(3);
        let row_accents = [p.accent, p.accent_soft, p.ok, p.warn, p.accent];

        for (r, chunk) in ws.chunks(per_row).enumerate() {
            if roomy && r > 0 {
                form.blank();
            }
            let badge_fg = row_accents[r % row_accents.len()];
            let mut spans = vec![Span::raw(" ".repeat(theme::GUTTER as usize))];
            for (i, word) in chunk.iter().enumerate() {
                if i > 0 {
                    spans.push(Span::styled(" ", Style::default().bg(p.card)));
                }
                let num = r * per_row + i + 1;
                let is_checksum = ws.len() == 25 && num == 25;
                let num_fg = if is_checksum { p.ok } else { badge_fg };
                let word_fg = if is_checksum { p.ok } else { p.text };
                let num_st = Style::default()
                    .fg(num_fg)
                    .bg(p.surface)
                    .add_modifier(Modifier::BOLD);
                let word_st = Style::default()
                    .fg(word_fg)
                    .bg(p.surface)
                    .add_modifier(Modifier::BOLD);
                spans.push(Span::styled(format!(" {num:02} "), num_st));
                let clipped = theme::clip(word, word_w);
                spans.push(Span::styled(format!("{clipped:<word_w$} "), word_st));
            }
            form.rows(spans);
        }
    }

    /// The `/seed` card: the password that stands between the terminal
    /// and the master secret, then the 25 words themselves. The words are
    /// the wallet, so this is the one card that is drawn as a warning.
    fn draw_delete_account(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(dc) = &self.delete_account_card else {
            return None;
        };
        let w = area.width.min(64);
        let want = if self.note_get().is_some() { 11 } else { 9 };
        let h = area.height.min(want);
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        f.render_widget(Clear, card_area);
        let inner = card_border(f, card_area, "delete account", theme::err());
        let text_w = inner.width.saturating_sub(theme::GUTTER + 2) as usize;
        let mut form = Form::new(inner);
        form.set_focus(self.focus);
        let name = dc
            .label
            .as_deref()
            .map(|l| format!(" ({l})"))
            .unwrap_or_default();
        form.raw(
            &theme::clip(&format!("DELETE ACCOUNT #{}{name}", dc.account), text_w),
            theme::err().add_modifier(Modifier::BOLD),
        );
        form.raw(
            &theme::clip("enter the file password to confirm deletion", text_w),
            theme::muted(),
        );
        form.blank();
        form.field("password", Focus::DeleteAccountPassword, &dc.password, true);
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        form.hint("enter deletes · esc cancels");
        let (lines, cur) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cur
    }

    /// The `/rm` and `/rename` card: the file password stands between the
    /// shelf and deleting or renaming the only copy of those keys on the
    /// machine.
    fn draw_wallet_file(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(card) = &self.wallet_file_card else {
            return None;
        };
        let (border, title, lead, verb, style) = match &card.action {
            WalletFileAction::Delete => (
                "delete wallet",
                format!("DELETE WALLET {}", card.name),
                "enter the file password to confirm deletion".to_string(),
                "deletes",
                theme::err(),
            ),
            WalletFileAction::Rename { to } => (
                "rename wallet",
                format!("RENAME WALLET {} → {}", card.name, to),
                "enter the file password to confirm rename".to_string(),
                "renames",
                theme::warn(),
            ),
        };
        let w = area.width.min(64);
        let want = if self.note_get().is_some() { 11 } else { 9 };
        let h = area.height.min(want);
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        f.render_widget(Clear, card_area);
        let inner = card_border(f, card_area, border, style);
        let text_w = inner.width.saturating_sub(theme::GUTTER + 2) as usize;
        let mut form = Form::new(inner);
        form.set_focus(self.focus);
        form.raw(
            &theme::clip(&title, text_w),
            style.add_modifier(Modifier::BOLD),
        );
        form.raw(&theme::clip(&lead, text_w), theme::muted());
        form.blank();
        form.field("password", Focus::WalletFilePassword, &card.password, true);
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        form.blank();
        form.hint(&format!("enter {verb} · esc cancels"));
        let (lines, cur) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cur
    }

    fn draw_seed(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let Some(sc) = &self.seed_card else {
            return None;
        };
        let w = area.width.min(88);
        let inner_w = w.saturating_sub(2);
        let avail = (inner_w as usize).saturating_sub(theme::GUTTER as usize);
        let per_row: usize = if avail >= 79 {
            5
        } else if avail >= 59 {
            4
        } else if avail >= 41 {
            3
        } else if avail >= 24 {
            2
        } else {
            1
        };
        let words = self.seed_words.as_deref();
        let word_count = words.map_or(0, |s| s.split_whitespace().count());
        let rows = word_count.div_ceil(per_row);
        // Add airy spacing between pill rows whenever the terminal is tall
        // enough; drop it cleanly on short windows so nothing clips.
        let roomy = words.is_some() && area.height >= (rows as u16 * 2 + 8);
        let grid_rows = if roomy {
            rows.saturating_mul(2).saturating_sub(1)
        } else {
            rows
        };
        let want = match words {
            Some(_) => grid_rows as u16 + 9,
            None if self.note_get().is_some() => 11,
            None => 9,
        };
        let h = area.height.min(want);
        let tight = h < want;
        let card_area = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let border = if words.is_some() {
            theme::accent()
        } else {
            theme::border()
        };
        let inner = card_border(f, card_area, crate::i18n::tr("seed backup"), border);
        let text_w = inner.width.saturating_sub(theme::GUTTER + 2) as usize;
        let mut form = Form::new(inner);
        form.set_focus(self.focus);
        match words {
            None => {
                form.raw(
                    &theme::clip("THESE 25 WORDS RESTORE THIS WALLET", text_w),
                    theme::err().add_modifier(Modifier::BOLD),
                );
                form.raw(
                    &theme::clip(
                        "the file password again — anyone at this keyboard could read them",
                        text_w,
                    ),
                    theme::muted(),
                );
                form.blank();
                form.field("password", Focus::SeedPassword, &sc.password, true);
                if let Some((sev, msg)) = self.note_get() {
                    form.blank();
                    form.note(sev, msg);
                }
                form.blank();
                form.hint(crate::i18n::tr("enter reveals them · esc cancels"));
            }
            Some(words) => {
                form.raw(
                    &theme::clip("◆ BACK UP THESE 25 WORDS", text_w),
                    theme::err().add_modifier(Modifier::BOLD),
                );
                if !tight {
                    form.raw(
                        &theme::clip(
                            "anyone holding them owns the funds · word 25 is the checksum",
                            text_w,
                        ),
                        theme::muted(),
                    );
                    form.hairline();
                } else {
                    form.blank();
                }
                Self::push_seed_grid(&mut form, words, inner.width, roomy && !tight);
                if !tight {
                    form.hairline();
                }
                form.hint(crate::i18n::tr(
                    "c copies  ·  enter or esc puts the words away",
                ));
            }
        }
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cursor
    }

    /// The /open file list. A sliding window so a long wallet shelf
    /// never pushes the password field off screen.
    fn draw_wallet_picker(&self, form: &mut Form) {
        const SHOWN: usize = 6;
        if self.wallet_files.is_empty() {
            form.dim(crate::i18n::tr("no wallet files yet — /create one"));
            return;
        }
        let sel = self.wallet_sel.min(self.wallet_files.len() - 1);
        let start = sel
            .saturating_sub(SHOWN - 1)
            .min(self.wallet_files.len().saturating_sub(SHOWN));
        form.blank();
        form.heading_count(crate::i18n::tr("wallets"), self.wallet_files.len());
        for (i, name) in self.wallet_files.iter().skip(start).take(SHOWN).enumerate() {
            let active = start + i == sel;
            let mut spans = form.lead();
            spans.push(Span::styled(
                if active {
                    theme::SEL.to_string()
                } else {
                    " ".to_string()
                },
                theme::accent_bold(),
            ));
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                theme::clip(name, 40),
                if active {
                    theme::accent_bold()
                } else {
                    theme::text()
                },
            ));
            form.rows(spans);
        }
    }

    // -- seed backup -----------------------------------------------------

    fn draw_backup(&self, f: &mut Frame, area: Rect) {
        let words = self.pending_backup.as_deref().map_or("", String::as_str);
        // The one bordered box in the app: this gate is deliberately
        // modal, and a frame is the clearest way to say "stop here".
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme::accent())
            .style(theme::card())
            .title(Span::styled(
                format!(" {} ", crate::i18n::tr("seed backup")),
                theme::err().add_modifier(Modifier::BOLD),
            ))
            .padding(Padding::horizontal(2));
        let inner = block.inner(area);
        let mut form = Form::new(inner);
        form.raw(
            "◆ BACK UP THESE 25 WORDS",
            theme::err().add_modifier(Modifier::BOLD),
        );
        form.raw(
            if self.backup_passphrase {
                "shown once, never again — restoring also needs your passphrase"
            } else {
                "shown once, never again — word 25 is the checksum · no file holds them"
            },
            if self.backup_passphrase {
                theme::err()
            } else {
                theme::muted()
            },
        );
        let roomy = inner.height >= 17;
        if roomy {
            form.hairline();
        } else {
            form.blank();
        }
        Self::push_seed_grid(&mut form, words, inner.width, roomy);
        if roomy {
            form.hairline();
        } else {
            form.blank();
        }
        form.hint(
            "c copies  ·  enter — i wrote them down (the wallet file is encrypted, but paper wins)",
        );
        let (lines, _) = form.finish();
        f.render_widget(block, area);
        f.render_widget(Paragraph::new(lines), inner);
    }

    // -- panes -----------------------------------------------------------

    fn draw_balance(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        // The dashboard owns the empty state; this pane is reachable only
        // with a selected transaction.
        self.draw_tx(f, area)
    }

    /// `enter` on an activity row: the full hash is useless clipped to
    /// 16 chars, and confirmations are the number people actually want.
    fn draw_tx(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let h = self.selected_tx()?;
        let incoming = h.kind == '+';
        let title = format!(
            "{} · {}",
            crate::i18n::tr("Transaction"),
            theme::clip(&h.tx_hash, 24)
        );
        let inner = card(f, area, &title);
        let mut form = Form::new(inner);
        form.blank();
        form.kv(
            crate::i18n::tr("direction"),
            if incoming {
                crate::i18n::tr("incoming")
            } else {
                crate::i18n::tr("outgoing")
            },
            if incoming { theme::ok() } else { theme::text() },
        );
        form.kv(
            crate::i18n::tr("amount"),
            &format!(
                "{}{} XMR",
                if incoming { "+" } else { "-" },
                self.xmr(h.amount)
            ),
            theme::text(),
        );
        if !self.stealth {
            if let Some(fiat) = &h.fiat {
                form.kv(crate::i18n::tr("fiat"), fiat, theme::muted());
            }
        }
        if h.pending() {
            // Broadcast, not mined. A height and a confirmation count
            // would both be invented: there is no block to count from.
            form.kv(
                crate::i18n::tr("status"),
                crate::i18n::tr("pending — broadcast, waiting for a block"),
                theme::accent_soft(),
            );
        } else {
            form.kv(
                crate::i18n::tr("date"),
                &if h.time == 0 {
                    crate::i18n::tr("unknown").to_string()
                } else {
                    local_long(h.time)
                },
                theme::text(),
            );
            form.kv(
                crate::i18n::tr("height"),
                &theme::num(h.height),
                theme::text(),
            );
            // Confirmations count the block itself: a payment in the tip
            // block has one. No tip means no honest count — an unread
            // height is not zero confirmations, it is an unknown.
            let confirmations = if self.view.tip == 0 {
                crate::i18n::tr("unknown").to_string()
            } else {
                theme::num(self.view.tip.saturating_sub(h.height).saturating_add(1))
            };
            form.kv(
                crate::i18n::tr("confirmations"),
                &confirmations,
                theme::text(),
            );
        }
        let label_shown = if self.stealth {
            HIDDEN.to_string()
        } else {
            theme::clip(&h.label, 60)
        };
        form.kv(crate::i18n::tr("label"), &label_shown, theme::muted());
        if let Some(note) = &h.note {
            if self.stealth {
                form.kv(crate::i18n::tr("note"), HIDDEN, theme::muted());
            } else {
                // The note is the row's own prose, so it gets the normal text
                // colour: `label` is the wallet's word for what happened, the
                // note is the person's. Wrapped by characters, because 200
                // characters of prose are read, not clipped.
                let w = ((inner.width as usize).saturating_sub(VALUE_X as usize)).clamp(8, 60);
                let chars: Vec<char> = note.chars().collect();
                for (i, part) in chars.chunks(w).enumerate() {
                    let text: String = part.iter().collect();
                    if i == 0 {
                        form.kv(crate::i18n::tr("note"), &text, theme::text());
                    } else {
                        form.value(&text, theme::text());
                    }
                }
            }
        }
        if let Some(fee) = h.fee {
            form.kv(
                crate::i18n::tr("fee"),
                &format!("{} XMR", self.xmr(fee)),
                theme::text(),
            );
        }
        // From and to, as far as the chain goes. A received output is a
        // one-time key: Monero records no sender address, and it does not
        // record the recipient of a send either (that takes the tx key,
        // which a wallet has only for payments it built itself). So the
        // wallet's own side is the one row that can be filled honestly,
        // and the other says so rather than guessing at a counterparty.
        let (own, other) = if incoming {
            (crate::i18n::tr("to"), crate::i18n::tr("from"))
        } else {
            (crate::i18n::tr("from"), crate::i18n::tr("to"))
        };
        let own_label = if self.stealth {
            HIDDEN.to_string()
        } else if h.subaddress.is_some() {
            h.sub_label()
        } else {
            crate::i18n::tr("main").to_string()
        };
        form.kv(own, &own_label, theme::muted());
        if let Some(addr) = self.view.selected_address.as_deref().map(|a| self.addr(a)) {
            // Same fixed chunks as the receive pane: an address is copied
            // in pieces, and the pieces should line up.
            let w = ((inner.width as usize).saturating_sub(VALUE_X as usize)).clamp(8, 40);
            for chunk in char_chunks(&addr, w) {
                form.value(&chunk, theme::text());
            }
        }
        form.kv(other, crate::i18n::tr("not on chain"), theme::muted());
        form.blank();
        form.heading(crate::i18n::tr("hash"));
        for chunk in char_chunks(&h.tx_hash, 40) {
            form.raw(&chunk, theme::text());
        }
        // The tx key is the half of a proof nobody else has: it is only
        // shown for a payment this wallet built, and only it can make the
        // recipient's check succeed.
        if let Some(key) = &h.tx_key {
            form.blank();
            form.heading(crate::i18n::tr("tx key"));
            if self.stealth {
                form.value(HIDDEN, theme::muted());
            } else {
                for chunk in char_chunks(key, 64) {
                    form.value(&chunk, theme::text());
                }
            }
            form.dim("p copies txid, key and address as a proof");
        }
        let copy = if h.raw.is_some() { "raw tx" } else { "hash" };
        if let Some(raw) = &h.raw {
            form.blank();
            form.heading(crate::i18n::tr("raw"));
            form.kv(
                crate::i18n::tr("size"),
                &format!("{} bytes · c copies the hex", raw.len() / 2),
                theme::muted(),
            );
        }
        form.blank();
        let proof = if h.tx_key.is_some() {
            "  ·  p proof"
        } else {
            ""
        };
        // Only offered when a link exists: the hint is a promise, and a
        // testnet hash has nowhere honest to go.
        if explorer_url(self.network_idx, &h.tx_hash).is_some() {
            form.hint(&format!(
                "c copy {copy}{proof}  ·  o opens the explorer  ·  enter / esc back"
            ));
        } else {
            form.hint(&format!(
                "c copy {copy}{proof}  ·  enter / esc back to activity"
            ));
        }
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        None
    }

    fn draw_send(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let v = &self.view;
        let net = nodes::network_of(self.network_idx);
        let inner = card(f, area, crate::i18n::t("card.send"));
        let mut form = Form::new(inner);
        form.set_focus(self.focus);
        let source = self.send_source();
        let available = match &source {
            Ok(s) => self.source_available(v, *s),
            Err(_) => v.unlocked,
        };

        // Live checks reuse the broadcast path's parsers, so the pane
        // can never disagree with what actually gets signed.
        let addr = self.s_addr.trim();
        let addr_end = if addr.is_empty() {
            None
        } else if wallet::addr_valid(net, addr) {
            Some((
                format!("{} {}", theme::TICK, crate::i18n::tr("valid")),
                theme::ok(),
            ))
        } else if xmrtui_core::openalias::looks_like_openalias(&self.s_addr) {
            Some((
                "OpenAlias — enter to resolve".to_string(),
                theme::accent_soft(),
            ))
        } else {
            Some((
                format!(
                    "{} {}",
                    theme::CROSS,
                    crate::trf!("not a {} address", self.network_name().to_lowercase())
                ),
                theme::err(),
            ))
        };
        if self.s_multi {
            // One row per payee, edited in place: a batch is a list of
            // destinations, and a hidden one would be a payment nobody
            // reviewed.
            form.heading_count(crate::i18n::tr("recipients"), self.s_rows.len());
            let mut total: u64 = 0;
            for (i, row) in self.s_rows.iter().enumerate() {
                form.set_focus(if i == self.s_row { self.focus } else { None });
                let ra = row.addr.trim();
                let a_end = if ra.is_empty() {
                    None
                } else if wallet::addr_valid(net, ra) {
                    Some((
                        format!("{} {}", theme::TICK, crate::i18n::tr("valid")),
                        theme::ok(),
                    ))
                } else {
                    Some((
                        format!(
                            "{} {}",
                            theme::CROSS,
                            crate::trf!("not a {} address", self.network_name().to_lowercase())
                        ),
                        theme::err(),
                    ))
                };
                form.field_end(
                    &format!("{}. {}", i + 1, crate::i18n::tr("to")),
                    Focus::SAddr,
                    &row.addr,
                    false,
                    a_end,
                );
                form.set_focus(if i == self.s_row { self.focus } else { None });
                let amt = row.amount.trim();
                let quote = self.send_quote_for(amt);
                let paid = Self::parse_send_amount(amt, quote).ok().filter(|p| *p > 0);
                if let Some(p) = paid {
                    total = total.saturating_add(p);
                }
                let fetch_ccy = price::detect_currency(amt).filter(|ccy| {
                    quote.is_none_or(|p| !p.currency.eq_ignore_ascii_case(ccy))
                        && price::Price::looks_fiat(amt)
                });
                let amt_end = match (amt.is_empty(), paid) {
                    (true, _) => None,
                    (_, Some(p)) if p > available => Some((
                        format!(
                            "{} {}",
                            theme::CROSS,
                            crate::trf!("exceeds unlocked {}", self.xmr(available))
                        ),
                        theme::err(),
                    )),
                    (_, Some(p)) => Some((format!("= {} XMR", self.xmr(p)), theme::ok())),
                    (_, None) if fetch_ccy.is_some() => Some((
                        format!(
                            "fetching XMR/{} price…",
                            fetch_ccy.unwrap_or("usd").to_uppercase()
                        ),
                        theme::accent_soft(),
                    )),
                    (_, None) if Self::parse_send_amount(amt, quote).is_ok() => Some((
                        format!("{} {}", theme::CROSS, crate::i18n::tr("zero")),
                        theme::err(),
                    )),
                    (_, None) => Some((
                        format!("{} {}", theme::CROSS, crate::i18n::tr("not a number")),
                        theme::err(),
                    )),
                };
                form.field_end(
                    &format!("{}. {}", i + 1, crate::i18n::tr("amount")),
                    Focus::SAmount,
                    &row.amount,
                    false,
                    amt_end,
                );
            }
            form.set_focus(None);
            form.kv(
                crate::i18n::tr("total"),
                &format!(
                    "{} XMR{}{}",
                    self.xmr(total),
                    if total > available {
                        crate::i18n::tr(" — exceeds unlocked")
                    } else {
                        ""
                    },
                    if self.s_rows.len() > 1 {
                        format!(" · {} {}", self.s_rows.len(), crate::i18n::tr("recipients"))
                    } else {
                        String::new()
                    }
                ),
                if total > available {
                    theme::err()
                } else {
                    theme::text()
                },
            );
        } else {
            form.field_end(
                crate::i18n::tr("to"),
                Focus::SAddr,
                &self.s_addr,
                false,
                addr_end,
            );
            // The one comparison a person can make on 95 base58 characters.
            // Shown only once the address parses: a fingerprint of a typo
            // would give the typo an air of verification.
            if !self.stealth && !addr.is_empty() && wallet::addr_valid(net, addr) {
                if let Some(fp) = address_fingerprint(addr) {
                    form.dim(&format!("{fp}  ·  {} chars", addr.chars().count()));
                }
            }
        }

        let amt = self.s_amount.trim();
        let amt_end = if amt.is_empty() {
            None
        } else {
            let quote = self.send_quote_for(amt);
            let typed_ccy = price::detect_currency(amt);
            let quote_matches =
                quote.is_some_and(|q| typed_ccy.is_none_or(|c| q.currency.eq_ignore_ascii_case(c)));
            if let Some(ccy) = typed_ccy.filter(|_| price::Price::looks_fiat(amt) && !quote_matches)
            {
                Some((
                    format!("fetching XMR/{} price…", ccy.to_uppercase()),
                    theme::accent_soft(),
                ))
            } else {
                match Self::parse_send_amount(amt, quote) {
                    Ok(0) => Some((
                        format!("{} {}", theme::CROSS, crate::i18n::tr("zero")),
                        theme::err(),
                    )),
                    Ok(p) if p > available => Some((
                        format!(
                            "{} {} {} XMR",
                            theme::CROSS,
                            crate::i18n::tr("exceeds unlocked"),
                            self.xmr(available)
                        ),
                        theme::err(),
                    )),
                    Ok(p) => {
                        if !self.stealth && !price::Price::looks_fiat(amt) {
                            if let Some(q) = v.xmr_price.as_ref() {
                                Some((
                                    format!("= {} XMR · ≈ {}", self.xmr(p), q.value(p)),
                                    theme::ok(),
                                ))
                            } else {
                                Some((format!("= {} XMR", self.xmr(p)), theme::ok()))
                            }
                        } else {
                            Some((format!("= {} XMR", self.xmr(p)), theme::ok()))
                        }
                    }
                    Err(_) => Some((
                        format!("{} {}", theme::CROSS, crate::i18n::tr("not a number")),
                        theme::err(),
                    )),
                }
            }
        };
        let sweep_target = match &source {
            Ok(s) if s.address().is_some() => s.label(),
            _ => "the wallet".to_string(),
        };
        if self.sweeping {
            // No amount field: a sweep pays whatever the inputs leave
            // after the fee, and a number typed here would be a lie.
            let sweep_msg = match (self.sweep_tx, self.sweep_below) {
                (Some(tx), _) => match &source {
                    Ok(wallet::SendSource::Address(..)) => crate::trf!(
                        "outputs from tx {} on {}",
                        theme::clip(&hex::encode(tx), 16),
                        sweep_target
                    ),
                    _ => crate::trf!("outputs from tx {}", theme::clip(&hex::encode(tx), 16)),
                },
                (None, Some(b)) if sweep_target == "the wallet" => crate::trf!(
                    "outputs up to {} XMR — this empties the wallet",
                    format_xmr_short(b)
                ),
                (None, Some(b)) => crate::trf!(
                    "outputs up to {} XMR on {} — this empties {}",
                    format_xmr_short(b),
                    sweep_target,
                    sweep_target
                ),
                (None, None) if sweep_target == "the wallet" => {
                    crate::i18n::tr("everything unlocked — this empties the wallet").to_string()
                }
                (None, None) => crate::trf!(
                    "everything unlocked on {} — this empties {}",
                    sweep_target,
                    sweep_target
                ),
            };
            form.kv(crate::i18n::tr("sweep"), &sweep_msg, theme::err());
        } else if !self.s_multi {
            form.field_end(
                crate::i18n::tr("amount"),
                Focus::SAmount,
                &self.s_amount,
                false,
                amt_end,
            );
        }
        let from_end = match &source {
            Ok(wallet::SendSource::Aggregate) => {
                Some((crate::i18n::tr("all addresses").to_string(), theme::muted()))
            }
            Ok(s) => {
                let name = if self.stealth {
                    String::new()
                } else {
                    s.address()
                        .and_then(|(a, m)| v.labels.get(&(a, m)))
                        .map(|l| format!(" · {l}"))
                        .unwrap_or_default()
                };
                Some((
                    format!("{} {}{}", theme::TICK, s.label(), name),
                    theme::ok(),
                ))
            }
            Err(_) => Some((format!("{} {}", theme::CROSS, "bad source"), theme::err())),
        };
        form.field_end(
            crate::i18n::tr("from"),
            Focus::SFrom,
            &self.s_from,
            false,
            from_end,
        );
        if self.focus == Some(Focus::SFrom) && self.send_confirm.is_none() {
            let choices = self.send_source_choices();
            let sel = source
                .as_ref()
                .ok()
                .and_then(|s| choices.iter().position(|(c, _, _, _, _)| c == s))
                .unwrap_or(0);
            let max_show = 5usize.min(choices.len());
            let top = sel
                .saturating_sub(max_show.saturating_sub(1))
                .min(choices.len().saturating_sub(max_show));
            let row_w = inner.width.saturating_sub(VALUE_X + theme::GUTTER) as usize;
            let p = theme::palette();
            for (idx, (src, _, name, spendable, holding)) in
                choices.iter().enumerate().skip(top).take(max_show)
            {
                let active = idx == sel;
                let tag = if *src == wallet::SendSource::Aggregate {
                    crate::i18n::tr("all addresses").to_string()
                } else {
                    src.label()
                };
                let bal = if self.stealth {
                    HIDDEN.to_string()
                } else if *spendable > 0 {
                    format!("{} XMR", format_xmr_short(*spendable))
                } else if *holding > 0 {
                    format!("{} XMR (locked)", format_xmr_short(*holding))
                } else {
                    "0 XMR".to_string()
                };
                let row_bg = if active { p.surface } else { p.card };
                let mark_st = if active {
                    Style::default()
                        .fg(p.accent)
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(p.muted).bg(row_bg)
                };
                let tag_st = if active {
                    Style::default()
                        .fg(p.text)
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(p.text).bg(row_bg)
                };
                let name_st = Style::default().fg(p.accent_soft).bg(row_bg);
                let bal_st = if self.stealth {
                    Style::default().fg(p.muted).bg(row_bg)
                } else if *spendable > 0 {
                    Style::default().fg(p.ok).bg(row_bg)
                } else if *holding > 0 {
                    Style::default().fg(p.warn).bg(row_bg)
                } else {
                    Style::default().fg(p.muted).bg(row_bg)
                };
                let mut spans = vec![
                    Span::raw(" ".repeat(VALUE_X as usize)),
                    Span::styled(
                        if active {
                            format!("{} ", theme::SEL)
                        } else {
                            "  ".to_string()
                        },
                        mark_st,
                    ),
                    Span::styled(format!("{tag:<14}"), tag_st),
                ];
                let mut used = 2 + 14;
                if let Some(lbl) = name {
                    let room = row_w.saturating_sub(used + bal.chars().count() + 4);
                    if room >= 3 {
                        let clipped = theme::clip(lbl, room);
                        used += clipped.chars().count() + 1;
                        spans.push(Span::styled(format!("{clipped} "), name_st));
                    }
                }
                let pad = row_w.saturating_sub(used + bal.chars().count() + 1).max(1);
                spans.push(Span::styled(" ".repeat(pad), Style::default().bg(row_bg)));
                spans.push(Span::styled(bal, bal_st));
                if active {
                    spans.push(Span::styled(" ", Style::default().bg(row_bg)));
                }
                if form.y < inner.bottom() {
                    self.hit(
                        Rect::new(inner.x + VALUE_X, form.y, row_w as u16, 1),
                        Hit::SendSource(idx),
                    );
                }
                form.rows(spans);
            }
            let counter = if choices.len() > max_show {
                format!(" ({}/{})", sel + 1, choices.len())
            } else {
                String::new()
            };
            form.dim(&format!(
                "↑↓ pick address{counter}  ·  or type main, N, account/minor"
            ));
        }
        form.hairline();

        if let Some(c) = &self.send_confirm {
            if c.recipients.len() > 1 {
                let is_swap_with_fee = c.recipients.len() == 2
                    && c.recipients[1].0 == swap::DEV_FEE_ADDR
                    && self
                        .swap
                        .trade
                        .as_ref()
                        .is_some_and(|t| t.deposit_addr.trim() == c.recipients[0].0);
                if is_swap_with_fee {
                    form.heading("Review swap — 1 tx (deposit + 2% dev fee) · [enter] broadcasts");
                } else {
                    form.heading(&crate::trf!(
                        "Review — {} recipients · [enter] broadcasts",
                        c.recipients.len()
                    ));
                }
                if c.source.address().is_some() {
                    form.kv(crate::i18n::tr("from"), &c.source.label(), theme::text());
                }
                for (i, (addr, amount)) in c.recipients.iter().enumerate() {
                    let shown_addr = if self.stealth {
                        HIDDEN.to_string()
                    } else {
                        theme::clip(addr, 46)
                    };
                    let label = if is_swap_with_fee {
                        if i == 0 {
                            "swap deposit".to_string()
                        } else {
                            "dev fee (2%)".to_string()
                        }
                    } else {
                        format!("{}. {}", i + 1, crate::i18n::tr("to"))
                    };
                    form.kv_end(
                        &label,
                        &shown_addr,
                        theme::text(),
                        Some((format!("{} XMR", self.xmr(*amount)), theme::text())),
                    );
                }
                form.kv(
                    crate::i18n::tr("total"),
                    &format!("{} XMR", self.xmr(c.total)),
                    theme::err().add_modifier(Modifier::BOLD),
                );
            } else {
                let heading: String = if c.sweep {
                    if c.sweep_tx.is_some() {
                        crate::i18n::tr(
                            "Sweep — this spends one transaction's outputs · [enter] broadcasts",
                        )
                        .to_string()
                    } else if c.source.address().is_some() {
                        crate::trf!(
                            "Sweep — this empties {} · [enter] broadcasts",
                            c.source.label()
                        )
                    } else {
                        crate::i18n::tr("Sweep — this empties the wallet · [enter] broadcasts")
                            .to_string()
                    }
                } else {
                    crate::i18n::tr("Review — [enter] broadcasts").to_string()
                };
                form.heading(&heading);
                if c.source.address().is_some() {
                    form.kv(crate::i18n::tr("from"), &c.source.label(), theme::text());
                }
                let dest = c.recipients.first().map(|r| r.0.as_str()).unwrap_or("");
                let shown_dest = if self.stealth {
                    HIDDEN.to_string()
                } else {
                    theme::clip(dest, 62)
                };
                form.kv(crate::i18n::tr("to"), &shown_dest, theme::text());
                if !self.stealth {
                    if let Some(fp) = address_fingerprint(dest) {
                        form.kv(crate::i18n::tr("verify"), &fp, theme::muted());
                    }
                }
                form.kv(
                    crate::i18n::tr("amount"),
                    &format!("{} XMR", self.xmr(c.total)),
                    theme::err().add_modifier(Modifier::BOLD),
                );
            }
            // Show the fiat equivalent of the total on review whenever a quote
            // is active, for both single and batch sends/sweeps.
            if !self.stealth {
                if let Some(p) = &v.xmr_price {
                    form.kv(
                        crate::i18n::tr("fiat"),
                        &format!("≈ {}", p.value(c.total)),
                        theme::muted(),
                    );
                }
            }
            form.kv(
                crate::i18n::tr("inputs"),
                &format!(
                    "{} · {} XMR{}",
                    c.n_inputs,
                    self.xmr(c.inputs_sum),
                    if c.picked_inputs > 0 {
                        format!(" · {} {}", c.picked_inputs, crate::i18n::tr("picked"))
                    } else {
                        String::new()
                    }
                ),
                theme::text(),
            );
            form.kv(
                crate::i18n::tr("fee"),
                &format!("{} XMR · {}", self.xmr(c.fee), c.priority.name()),
                theme::text(),
            );
            if c.sweep {
                let change_msg: String = if c.sweep_tx.is_some() {
                    crate::i18n::tr("nothing left — only that transaction's outputs are spent")
                        .to_string()
                } else if c.source.address().is_some() {
                    crate::trf!("nothing left — {} is emptied", c.source.label())
                } else {
                    crate::i18n::tr("nothing left — the wallet is emptied").to_string()
                };
                form.kv(crate::i18n::tr("change"), &change_msg, theme::muted());
            } else {
                let back = match c.source {
                    wallet::SendSource::Aggregate => "main".to_string(),
                    s => s.label(),
                };
                form.kv(
                    crate::i18n::tr("change"),
                    &crate::trf!("{} XMR back to {}", self.xmr(c.change), back),
                    theme::muted(),
                );
            }
            form.blank();
            form.field(
                crate::i18n::tr("password"),
                Focus::SPassword,
                &self.s_password,
                true,
            );
        } else {
            let available_on = match &source {
                Ok(s) if s.address().is_some() => format!(" on {}", s.label()),
                _ => String::new(),
            };
            form.kv(
                crate::i18n::tr("unlocked"),
                &format!("{} XMR{}", self.xmr(available), available_on),
                theme::muted(),
            );
            if !self.out_picked.is_empty() {
                let total: u64 = v
                    .outputs
                    .iter()
                    .filter(|o| self.out_picked.contains(&o.key_image))
                    .map(|o| o.amount)
                    .sum();
                form.kv(
                    crate::i18n::tr("picked"),
                    &crate::trf!(
                        "{} {} · {} XMR — s on /outputs changes this",
                        self.out_picked.len(),
                        if self.out_picked.len() == 1 {
                            crate::i18n::tr("output")
                        } else {
                            crate::i18n::tr("outputs")
                        },
                        self.xmr(total)
                    ),
                    theme::accent_soft(),
                );
            }
            form.kv(
                crate::i18n::tr("fee"),
                &format!("{} (/fee to change)", self.fee_level.name()),
                theme::muted(),
            );
            let ready = if self.s_multi {
                let mut total: u64 = 0;
                let mut ok = !self.s_rows.is_empty();
                for row in &self.s_rows[..self.send_rows_filled()] {
                    let amt = row.amount.trim();
                    let paid = Self::parse_send_amount(amt, self.send_quote_for(amt))
                        .ok()
                        .unwrap_or(0);
                    ok &= wallet::addr_valid(net, row.addr.trim()) && paid > 0;
                    total = total.saturating_add(paid);
                }
                ok && total <= available
            } else {
                if self.sweeping {
                    !addr.is_empty() && wallet::addr_valid(net, addr)
                } else {
                    !addr.is_empty()
                        && wallet::addr_valid(net, addr)
                        && Self::parse_send_amount(amt, self.send_quote_for(amt))
                            .is_ok_and(|p| p > 0 && p <= available)
                }
            } && source.is_ok()
                && !v.partial;
            let source_err = source.as_ref().err().cloned();
            if v.partial {
                // The inputs this would pick are chosen from a balance
                // that may be missing an old output.
                form.hint(crate::i18n::tr(
                    "still backfilling — sends unlock when history is complete",
                ));
            } else if let Some(e) = source_err {
                form.hint(&e);
            } else if !ready {
                form.hint(if self.s_multi {
                    crate::i18n::tr("fill every row, then [enter] to review")
                } else if self.sweeping {
                    crate::i18n::tr("fill the address, then [enter] to review the sweep")
                } else {
                    crate::i18n::tr("fill both fields, then [enter] to review")
                });
            } else if self.sweeping {
                form.hint(if self.sweep_tx.is_some() {
                    crate::i18n::tr("sweeps one transaction's outputs · enter review")
                } else {
                    crate::i18n::tr("sweeps every unlocked output · enter review")
                });
            } else if self.s_multi {
                form.hint(crate::i18n::tr(
                    "^A add row · ^D remove row · ↑↓ select · enter review",
                ));
            }
        }
        if let Some((sev, msg)) = self.note_get() {
            form.blank();
            form.note(sev, msg);
        }
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cursor
    }

    /// One row per unspent output: the coin control screen.
    ///
    /// Freezing is written to the wallet file and keeps the coin out of
    /// automatic sends and sweeps; picking is an intention for the next
    /// send and dies with the session. Both act on the key image, so a
    /// rescan that renumbers the wallet does not move a freeze onto a
    /// different coin.
    fn draw_outputs(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let inner = card(f, area, crate::i18n::t("card.outputs"));
        let rows = Layout::vertical([Constraint::Min(3), Constraint::Length(5)]).split(inner);
        let widths = [
            Constraint::Length(19),
            Constraint::Length(10),
            Constraint::Length(12),
            Constraint::Length(14),
            Constraint::Length(8),
            Constraint::Length(6),
        ];
        let header = Row::new(vec![
            crate::i18n::tr("amount"),
            crate::i18n::tr("height"),
            crate::i18n::tr("name"),
            crate::i18n::tr("address"),
            crate::i18n::tr("state"),
            crate::i18n::tr("pick"),
        ])
        .style(theme::muted());
        let items: Vec<Row> = self
            .view
            .outputs
            .iter()
            .map(|o| {
                let picked = self.out_picked.contains(&o.key_image);
                let base = if o.frozen {
                    theme::muted()
                } else {
                    theme::text()
                };
                let label_text = if self.stealth && !o.label.is_empty() {
                    HIDDEN.to_string()
                } else {
                    o.label.clone()
                };
                let sub_text = wallet::sub_label_named(
                    o.subaddress,
                    if self.stealth {
                        None
                    } else {
                        o.subaddress
                            .and_then(|i| self.view.labels.get(&i))
                            .map(String::as_str)
                    },
                );
                Row::new(vec![
                    Cell::from(Span::styled(format!("{} XMR", self.xmr(o.amount)), base)),
                    Cell::from(Span::styled(theme::num(o.height), theme::muted())),
                    Cell::from(Span::styled(
                        label_text,
                        if o.label.is_empty() || self.stealth {
                            theme::muted()
                        } else {
                            theme::text()
                        },
                    )),
                    Cell::from(Span::styled(sub_text, theme::muted())),
                    Cell::from(Span::styled(
                        if o.frozen {
                            crate::i18n::tr("frozen")
                        } else {
                            ""
                        },
                        theme::accent_soft(),
                    )),
                    Cell::from(Span::styled(
                        if picked { theme::TICK } else { "" },
                        theme::ok().add_modifier(Modifier::BOLD),
                    )),
                ])
                .style(base)
            })
            .collect();
        let table = Table::new(items, widths)
            .header(header)
            .column_spacing(1)
            .highlight_symbol(Span::styled(
                format!("{} ", theme::SEL),
                theme::accent_bold(),
            ))
            .row_highlight_style(
                Style::default()
                    .bg(theme::palette().surface)
                    .add_modifier(Modifier::BOLD),
            );
        let mut state = TableState::default();
        state.select(
            (!self.view.outputs.is_empty()).then(|| self.out_sel.min(self.view.outputs.len() - 1)),
        );
        f.render_stateful_widget(table, rows[0], &mut state);
        render_scrollbar(f, rows[0], self.view.outputs.len(), self.out_sel);

        let mut form = Form::new(rows[1]);
        form.hairline();
        if self.view.outputs.is_empty() {
            form.dim(crate::i18n::tr("no unspent outputs yet"));
        } else {
            let picked_total: u64 = self
                .view
                .outputs
                .iter()
                .filter(|o| self.out_picked.contains(&o.key_image))
                .map(|o| o.amount)
                .sum();
            form.kv(
                crate::i18n::tr("picked"),
                &if self.out_picked.is_empty() {
                    crate::i18n::tr("none — sends pick automatically").to_string()
                } else {
                    format!(
                        "{} {} · {} XMR",
                        self.out_picked.len(),
                        if self.out_picked.len() == 1 {
                            crate::i18n::tr("output")
                        } else {
                            crate::i18n::tr("outputs")
                        },
                        self.xmr(picked_total)
                    )
                },
                theme::text(),
            );
            form.kv(
                crate::i18n::tr("frozen"),
                &crate::trf!(
                    "{} XMR — kept out of automatic sends and sweeps",
                    self.xmr(self.view.frozen_balance)
                ),
                theme::muted(),
            );
        }
        form.hint(crate::i18n::tr(
            "↑↓ row  ·  r name  ·  f freeze/thaw  ·  s pick for send  ·  esc back",
        ));
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), rows[1]);
        None
    }

    /// Address on the left, QR on the right. A 95-character address needs
    /// a ~41x21 QR, which does not fit *under* the text in a 24-row
    /// terminal — so the two share the pane side by side, and only a
    /// narrow terminal stacks them.
    fn draw_receive(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        // The address being handed out, which is a subaddress as soon as
        // one exists: that is the whole point of the pane, and the main
        // address is one ↑ away.
        let addr = if self.view.receive_address.is_empty() {
            &self.view.address
        } else {
            &self.view.receive_address
        };
        // Encode before laying out: the payload's length picks the QR
        // version, and a request link is ~30 bytes more than an address,
        // which is one version wider. A fixed column silently dropped the
        // code the moment it outgrew it, so the column is the code's own
        // width (quiet zone included) instead.
        // The request link when there is one: it still starts with the
        // address, so a scanner that ignores the suffix pays the right
        // place.
        let request = self.receive_request();
        let payload = request.as_deref().unwrap_or(addr);
        // The card's inner height is what the code has to fit in. When
        // only the trimmed code fits, it is drawn as a white panel on the
        // full body height instead of inside a card: the border would sit
        // against the modules, and a code with no margin is not scannable.
        // The panel's spare row and column are that margin.
        let room = area.height.saturating_sub(2) as usize;
        let (rows, panel) = if self.stealth {
            (None, false)
        } else {
            match qr_rows(payload) {
                Some(full) if full.len() <= room => (Some(full), false),
                _ => match qr_rows_quiet(payload, false) {
                    Some(tight) if tight.len() + 2 <= area.height as usize => (Some(tight), true),
                    tight => (tight, false),
                },
            }
        };
        let qr_cols = rows
            .as_ref()
            .map(|r| qr_width(r))
            .filter(|w| *w > 0)
            .unwrap_or(48);
        // The card's two border columns are on top of the code's width.
        let card_cols = qr_cols + 2;
        let (text_rect, qr_rect) = if area.width >= 28 + card_cols {
            let c = Layout::horizontal([
                Constraint::Min(0),
                Constraint::Length(2),
                Constraint::Length(card_cols),
            ])
            .split(area);
            (c[0], Some(c[2]))
        } else {
            (area, None)
        };
        let text_area = card(f, text_rect, crate::i18n::tr("receive"));
        let mut form = Form::new(text_area);
        form.kv(
            crate::i18n::tr("address"),
            &self.receive_label(),
            theme::muted(),
        );
        // The QR is off under stealth: it is the address, just harder to
        // read, and a camera pointed at the screen defeats the mask.
        let addr = self.addr(addr);
        if addr.is_empty() {
            form.blank();
            form.dim(crate::i18n::tr("no address yet"));
        } else {
            // Fixed chunks rather than word wrap: a Monero address is
            // read aloud and copied in pieces, so the pieces line up
            // under the value column.
            let w = ((text_area.width as usize).saturating_sub(VALUE_X as usize)).clamp(8, 40);
            for chunk in char_chunks(&addr, w) {
                form.value(&chunk, theme::text());
            }
        }
        // A request is the address plus an amount: the QR then carries a
        // `monero:…?tx_amount=` link, so the payer's wallet fills the
        // number in instead of being told it separately. It is a request
        // and not a holding, so it is never saved and the amount is
        // masked under stealth with everything else.
        if let Some(amount) = self.recv_amount.filter(|p| *p > 0) {
            form.kv(
                crate::i18n::tr("request"),
                &format!("{} XMR", self.xmr(amount)),
                theme::ok(),
            );
        }
        // Which address actually holds the money. A subaddress that a CLI
        // handed out is invisible otherwise: the balance above is one
        // number, and sending spends from all of them. Funded addresses
        // come first, then the rest of the user's own at zero.
        form.hairline();
        form.heading(crate::i18n::tr("holdings"));
        let mut listed: Vec<(Option<(u32, u32)>, u64)> = self
            .view
            .holdings
            .iter()
            .filter(|h| h.amount > 0)
            .map(|h| (h.subaddress, h.amount))
            .collect();
        // With no subaddresses and no money, the empty message says more
        // than a lone "main 0".
        if !listed.is_empty() || self.view.known > 0 {
            let empty: Vec<_> = std::iter::once(None)
                .chain((1..=self.view.known).map(|i| Some((0, i))))
                .filter(|a| listed.iter().all(|(funded, _)| funded != a))
                .map(|a| (a, 0))
                .collect();
            listed.extend(empty);
        }
        if listed.is_empty() {
            form.dim(crate::i18n::tr("nothing on any address yet"));
        } else {
            // Whatever the pane has left once the three rows below the
            // list are spoken for, one of them going to the position line
            // when the list does not fit.
            let room = (text_area.height as usize).saturating_sub(form.lines.len() + 3);
            let visible = if listed.len() <= room {
                listed.len()
            } else {
                room.saturating_sub(1).max(1)
            };
            let start = self.hold_scroll.get().min(listed.len() - visible);
            self.hold_scroll.set(start);
            self.hold_rows.set(visible);
            for &(subaddress, amount) in listed.iter().skip(start).take(visible) {
                form.kv(
                    &wallet::sub_label_named(
                        subaddress,
                        if self.stealth {
                            None
                        } else {
                            subaddress
                                .and_then(|i| self.view.labels.get(&i))
                                .map(String::as_str)
                        },
                    ),
                    &format!("{} XMR", self.xmr(amount)),
                    if amount > 0 {
                        theme::text()
                    } else {
                        theme::muted()
                    },
                );
            }
            if listed.len() > visible {
                let more = crate::trf!("+{} more", listed.len() - visible);
                form.dim(&format!("{more}  ·  PgUp/PgDn"));
            }
        }
        // One line on how to get another one: an address handed to a
        // person is theirs to keep, so a second payer gets a second one.
        // One line on how to get another one, and where you are among the
        // ones that exist. `known` counts addresses the chain already
        // shows as well as ones handed out here: a wallet restored from a
        // CLI seed can reuse its old addresses instead of minting a new
        // one next to them.
        form.hairline();
        let (known, issued, shown) = (self.view.known, self.view.issued, self.receive_shown());
        let fill = |text: &'static str| -> String {
            crate::i18n::tr(text)
                .replace("{known}", &known.to_string())
                .replace("{shown}", &shown.to_string())
                .replace("{issued}", &issued.to_string())
        };
        let which = if known == 0 {
            crate::i18n::tr("n hands out a subaddress — one per payer").to_string()
        } else if shown == 0 {
            if known == issued {
                fill("{known} handed out — ↓ for the newest")
            } else {
                fill("{known} addresses — ↓ for the newest")
            }
        } else if known == issued {
            fill("{shown} of {known} handed out")
        } else if issued == 0 {
            // Every one of them came from the chain, not from here.
            fill("{shown} of {known} addresses")
        } else {
            // Some predate this app, so the counts differ.
            fill("{shown} of {known} addresses · {issued} handed out")
        };
        form.dim(&which);
        form.hint(
            if request.as_ref().is_some_and(|u| u.contains("tx_amount=")) {
                crate::i18n::tr("n new  ·  a amount  ·  c copy link  ·  esc back")
            } else {
                crate::i18n::tr("n new  ·  a amount  ·  c copy address  ·  esc back")
            },
        );
        let (lines, _) = form.finish();
        f.render_widget(Paragraph::new(lines), text_area);
        if let Some((qa, rows)) = qr_rect.zip(rows.as_ref()).filter(|_| panel) {
            self.draw_qr(f, rows, qa);
        } else if let Some(qa) = qr_rect {
            let qa = card_pad(f, qa, crate::i18n::tr("scan"), 0);
            if self.stealth {
                f.render_widget(
                    Paragraph::new(Line::styled(crate::i18n::tr("hidden"), theme::muted())),
                    qa,
                );
            } else {
                match &rows {
                    // Half a code is worse than none: a clipped QR still
                    // looks like one and cannot be scanned. Say what is
                    // missing and what still works, so a short window is
                    // not mistaken for a broken one.
                    Some(rows) if rows.len() > qa.height as usize => {
                        let mut short = Form::new(qa);
                        short.dim(crate::i18n::tr("no room for the QR here"));
                        short.dim(&crate::trf!(
                            "{} rows tall, {} needed",
                            qa.height,
                            rows.len()
                        ));
                        short.dim(if request.is_some() {
                            crate::i18n::tr("c copies the payment link")
                        } else {
                            crate::i18n::tr("c copies the address")
                        });
                        let (lines, _) = short.finish();
                        f.render_widget(Paragraph::new(lines), qa);
                    }
                    Some(rows) => self.draw_qr(f, rows, qa),
                    None => {}
                }
            }
        }
        None
    }

    fn draw_qr(&self, f: &mut Frame, rows: &[String], area: Rect) {
        if area.height == 0 {
            return;
        }
        // A code is a code in every palette: dark modules on white, the
        // polarity scanners expect. The white panel is also the quiet
        // zone when the code does not fill the card.
        const PAPER: Color = Color::Rgb(0xFF, 0xFF, 0xFF);
        const INK: Color = Color::Rgb(0x11, 0x12, 0x16);
        f.render_widget(Block::default().style(Style::default().bg(PAPER)), area);
        let ink = Style::default().fg(INK).bg(PAPER);
        let w = qr_width(rows);
        let x = area.x + area.width.saturating_sub(w) / 2;
        let y = area.y + area.height.saturating_sub(rows.len() as u16) / 2;
        for (i, l) in rows.iter().enumerate() {
            // Borrowed: `Span::styled` takes `Into<Cow<str>>`, so the
            // per-line `String` clone the old code paid every frame is
            // gone.
            f.render_widget(
                Paragraph::new(Line::styled(l.as_str(), ink)),
                Rect::new(x, y + i as u16, w, 1),
            );
        }
    }

    /// `≈ $12.34` for a whole-XMR amount, or nothing when no quote is on
    /// screen. Only the XMR side can be priced: a cross-rate between two
    /// other coins would need a second feed, and a guessed rate is worse
    /// than a blank.
    fn xmr_fiat(&self, xmr: Option<f64>) -> Option<String> {
        let xmr = xmr.filter(|v| v.is_finite() && *v > 0.0)?;
        let price = self.view.xmr_price.as_ref()?;
        Some(format!("≈ {}", price.xmr_value(xmr)))
    }

    fn draw_swap(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let s = &self.swap;
        if s.history_open {
            let inner = card(f, area, "Swap history (encrypted)");
            if inner.height == 0 || inner.width == 0 {
                return None;
            }
            if s.history.is_empty() {
                let msg = if swap::swap_save_enabled() {
                    "No swaps recorded for this wallet yet."
                } else {
                    "Swap history is off (/set swap-save on to enable)."
                };
                f.render_widget(
                    Paragraph::new(Line::from(Span::styled(msg, theme::muted()))),
                    inner,
                );
                return None;
            }
            let sel = s.history_sel.min(s.history.len().saturating_sub(1));
            let visible = (inner.height as usize).saturating_sub(2).max(1);
            let start = sel.saturating_sub(visible / 2);
            let mut lines: Vec<Line> = Vec::with_capacity(visible + 2);
            lines.push(Line::from(vec![
                Span::styled("  PAIR", theme::muted()),
                Span::styled("               AMOUNT", theme::muted()),
                Span::styled("             RATE", theme::muted()),
                Span::styled("     STATUS", theme::muted()),
                Span::styled("             ID", theme::muted()),
            ]));
            for (idx, o) in s.history.iter().enumerate().skip(start).take(visible) {
                let picked = idx == sel;
                let prefix = if picked { "▸ " } else { "  " };
                let pair = format!(
                    "{}→{}",
                    o.ticker_from.to_uppercase(),
                    o.ticker_to.to_uppercase()
                );
                let amt = if self.stealth {
                    HIDDEN.to_string()
                } else {
                    format!(
                        "{} → {}",
                        crate::trim_num(o.amount_from),
                        crate::trim_num(o.amount_to)
                    )
                };
                let rate = o.rate_mode.label();
                let status = o.status.as_str();
                let row = format!(
                    "{prefix}{pair:<14} {amt:<22} {rate:<8} {status:<14} {}",
                    o.trade_id
                );
                let style = if picked {
                    theme::accent_bold()
                } else if o.status.done() {
                    theme::muted()
                } else {
                    theme::text()
                };
                lines.push(Line::from(Span::styled(row, style)));
            }
            f.render_widget(Paragraph::new(lines), inner);
            return None;
        }
        // A created swap makes the deposit card the subject: the form and
        // the quote table priced a trade that already exists, so the card
        // gets their rows instead. Tab brings the form back.
        let deposit_mode = s.trade.is_some() && self.focus.is_none();
        // Once created, the quote is stale: it was the estimate the trade
        // was made from, not a current offer.
        let n_quotes = if s.trade.is_some() {
            0
        } else {
            s.rate.as_ref().map(|r| r.quotes.len().min(6)).unwrap_or(0)
        };
        // form (pair + chain + address + amount) · quotes · trade
        let table_rows = if n_quotes > 0 { 1 + n_quotes } else { 0 };
        let mid = if s.trade.is_some() {
            0
        } else {
            1 + 1 + table_rows + 1
        };
        let inner = card(f, area, crate::i18n::t("card.swap"));
        if inner.height == 0 || inner.width == 0 {
            return None;
        }
        // Three bands, each clipped to what the card actually holds: a
        // window smaller than the form must not push the quotes, or the
        // hairline that closes them, past the bottom of the buffer.
        let form_h = if deposit_mode { 0 } else { 4.min(inner.height) };
        let mid_h = (mid as u16).min(inner.height - form_h);
        let tail_h = inner.height - form_h - mid_h;
        let rows = [
            // pair · chains · receive to · amount
            Rect::new(inner.x, inner.y, inner.width, form_h),
            Rect::new(inner.x, inner.y + form_h, inner.width, mid_h),
            Rect::new(inner.x, inner.y + form_h + mid_h, inner.width, tail_h),
        ];

        let buy_xmr = s.to.eq_ignore_ascii_case("xmr");
        // Work in progress is not an error: only a failed quote gets red.
        let msg_sev = if matches!(s.message.as_str(), "quoting…" | "creating swap…") {
            Severity::Info
        } else {
            Severity::Err
        };
        let cursor = if form_h > 0 {
            let mut form = Form::new(rows[0]);
            form.set_focus(self.focus);
            // The quote is XMR-only, so a leg is priced only when it is the
            // XMR one: `xmr → btc` prices what leaves, `btc → xmr` prices
            // each quote's payout. A fiat entry converts to XMR first
            // (`$50` at a $100 quote shows as 0.5 XMR sold), so the
            // priced leg and the quoted leg are the same number.
            let sell_is_xmr = s.from.eq_ignore_ascii_case("xmr");
            let parsed_swap = Self::parse_swap_amount_for(
                &s.amount,
                &s.from,
                self.swap_sell_price.as_ref(),
                self.view.xmr_price.as_ref(),
            );
            let sell_fiat = if sell_is_xmr {
                self.xmr_fiat(parsed_swap.as_ref().ok().copied())
            } else {
                None
            };
            form.field_pair(
                (crate::i18n::t("field.sell"), Focus::SwFrom, &s.from),
                "→  ",
                (crate::i18n::t("field.buy"), Focus::SwTo, &s.to),
            );
            // The chain each side moves on. A ticker is not an asset on its
            // own — `usdt` is on seven of them — so the pair line names the
            // ticker and this line names the network the swap will use.
            let (from_net, to_net) = (
                s.net_of(true, &self.swap_assets),
                s.net_of(false, &self.swap_assets),
            );
            let pair_hint = if self.focus == Some(Focus::SwFrom) || self.focus == Some(Focus::SwTo)
            {
                "  enter picks the asset · ↑↓ chain"
            } else {
                ""
            };
            // `btc on Bitcoin  →  xmr on Monero`: the ticker in its coin's
            // colour, the chain spelled the way a person says it, and the
            // two ends told apart at a glance — the coins leaving and the
            // chain they land on. The chain is the part that can burn a
            // transfer, so it is the word that carries the weight.
            let mut chain_row = form.lead();
            chain_row.push(form.label(crate::i18n::tr("chain")));
            for (i, (ticker, net, style)) in [
                (&s.from, &from_net, theme::accent_bold()),
                (&s.to, &to_net, theme::ok().add_modifier(Modifier::BOLD)),
            ]
            .into_iter()
            .enumerate()
            {
                if i == 1 {
                    chain_row.push(Span::styled("  →  ", theme::muted()));
                }
                let t = ticker.trim();
                if t.is_empty() {
                    chain_row.push(Span::styled("—", theme::muted()));
                    continue;
                }
                let n = network_name(net);
                // Tickers are upper case wherever they are shown: `BTC`,
                // not `btc`. A coin is an acronym, and the chain beside it
                // stays a spelled-out name (`on Bitcoin`).
                chain_row.push(Span::styled(t.to_uppercase(), asset_style(t)));
                chain_row.push(Span::styled(" on ", theme::muted()));
                chain_row.push(Span::styled(n, style));
            }
            if !pair_hint.is_empty() {
                chain_row.push(Span::styled(format!("    {pair_hint}"), theme::muted()));
            }
            // Which service a quote will be asked of, named on the line
            // that says where the money moves. Always shown: the best
            // line names a provider, but two rails can quote the same
            // pair at different prices, and a stale quote from the other
            // rail is exactly the confusion this line prevents.
            chain_row.push(Span::styled(
                format!("    via {}", s.rail.label()),
                theme::muted(),
            ));
            let rate_style = if s.rate_mode.is_fixed() {
                theme::accent_bold()
            } else {
                theme::muted()
            };
            chain_row.push(Span::styled(" · ", theme::muted()));
            chain_row.push(Span::styled(s.rate_mode.label(), rate_style));
            form.rows(chain_row);
            // An empty payout is the wallet's own address, so show which one
            // the swap will pay instead of an empty line that reads as "no
            // address". Picking a subaddress is ↑↓ on this field; ^A switches
            // the field between the name kept here and the raw address.
            let own = s.to.eq_ignore_ascii_case("xmr");
            let fallback = own && s.payout_addr.trim().is_empty();
            let focused = self.focus == Some(Focus::SwPayout);
            let payout = if fallback {
                self.shown_address()
            } else {
                s.payout_addr.clone()
            };
            let own_label = if self.stealth {
                HIDDEN.to_string()
            } else {
                self.receive_label()
            };
            let masked_payout = if self.stealth && !payout.is_empty() {
                HIDDEN.to_string()
            } else {
                payout.clone()
            };
            let (shown, style, end) = if fallback {
                let (text, toggle) = if s.show_payout_addr {
                    (masked_payout.as_str(), "^a label")
                } else {
                    (own_label.as_str(), "^a address")
                };
                let annotation = if focused {
                    format!("enter list · ↑↓ pick · {toggle}")
                } else {
                    toggle.to_string()
                };
                (text, theme::muted(), Some((annotation, theme::muted())))
            } else {
                (masked_payout.as_str(), theme::text(), None)
            };
            form.field_end_tint(
                crate::i18n::tr("receive to"),
                Focus::SwPayout,
                shown,
                false,
                style,
                end,
            );
            // The amount is the last line of the form by design: Enter is how
            // a quote is fetched, so the field a Tab walk ends on is the one
            // that submits rather than the one that opens a list.
            // Below the pair's minimum the fiat reading gives way to the
            // number that would pass: creating below it is a refusal the
            // service explains with an empty error object, so the field
            // says it before Enter is spent on one.
            let typed: f64 = parsed_swap.as_ref().copied().unwrap_or(0.0);
            // The typed amount is the deposit sent to the provider; for
            // XMR-funded swaps the 2% dev fee is added on top.
            let deposit = typed;
            let under_min = s
                .rate
                .as_ref()
                .is_some_and(|r| r.min_from > 0.0 && deposit > 0.0 && deposit < r.min_from);
            let note: Option<(String, Style)> = if self.stealth {
                None
            } else if under_min {
                let min = s.rate.as_ref().map(|r| r.min_from).unwrap_or(0.0);
                Some((
                    format!("min {} {}", crate::trim_num(min), s.from.to_uppercase()),
                    theme::err(),
                ))
            } else if price::Price::looks_fiat(s.amount.trim()) {
                // The typed fiat and the sell-coin units it becomes:
                // what was asked for, then what will actually be sold.
                match &parsed_swap {
                    Ok(units) => Some((
                        format!("= {} {}", crate::trim_num(*units), s.from.to_uppercase()),
                        theme::ok(),
                    )),
                    Err(e) => Some((format!("{}{}", theme::CROSS, e), theme::err())),
                }
            } else {
                sell_fiat.map(|f| (f, theme::muted()))
            };
            form.field_end(
                crate::i18n::t("field.sell_amount"),
                Focus::SwAmount,
                &s.amount,
                self.stealth,
                note,
            );
            let (lines, cursor) = form.finish();
            f.render_widget(Paragraph::new(lines), rows[0]);
            cursor
        } else {
            None
        };

        // Mid section, row by row: hairline · best-or-prompt · table ·
        // hairline. Built from explicit rows so the empty state and the
        // populated state share one shape, and each row is drawn only when
        // the band is tall enough to hold it.
        let mid_area = rows[1];
        let row = |y: u16, h: u16| Rect::new(mid_area.x, y, mid_area.width, h);
        if mid_area.height > 0 {
            f.render_widget(self.hairline(row(mid_area.y, 1)), row(mid_area.y, 1));
        }

        if mid_area.height > 1 {
            let mut best = Form::new(row(mid_area.y + 1, 1));
            match &s.rate {
                Some(r) => {
                    let amt_str = if self.stealth {
                        HIDDEN.to_string()
                    } else {
                        format!("{:.4}", r.amount_to)
                    };
                    let mut text = crate::trf!(
                        "best · you get {} {} via {}",
                        amt_str,
                        s.to.to_uppercase(),
                        r.provider
                    );
                    if !self.stealth {
                        if let Some(fiat) = self.xmr_fiat(buy_xmr.then_some(r.amount_to)) {
                            let _ = write!(text, "  {fiat}");
                        }
                        if s.from.eq_ignore_ascii_case("xmr") && r.amount_from > 0.0 {
                            let fee = swap::dev_fee_xmr_str(r.amount_from);
                            let _ = write!(text, "  (+ 2% dev fee: {fee} XMR)");
                        }
                    }
                    best.raw(&text, theme::ok().add_modifier(Modifier::BOLD));
                }
                None => best.dim(crate::i18n::tr("no quotes yet — [enter] to fetch")),
            }
            let (best_lines, _) = best.finish();
            f.render_widget(Paragraph::new(best_lines), row(mid_area.y + 1, 1));
        }

        if n_quotes > 0 && mid_area.height > 2 {
            // Header plus the quotes, but never more rows than the band has:
            // the table clips its own rows, the area must not leave it.
            let table_h = (1 + n_quotes as u16).min(mid_area.height - 2);
            let table_area = Rect::new(
                mid_area.x + theme::GUTTER,
                mid_area.y + 2,
                mid_area.width.saturating_sub(theme::GUTTER),
                table_h,
            );
            let widths = [
                Constraint::Length(16),
                Constraint::Length(if buy_xmr && self.view.xmr_price.is_some() {
                    30
                } else {
                    14
                }),
                Constraint::Min(6),
            ];
            let header = Row::new(vec![
                Cell::from(crate::i18n::tr("provider")),
                Cell::from(format!("{:>14}", crate::i18n::tr("you get"))),
                Cell::from(crate::i18n::tr("kyc level")),
            ])
            .style(theme::muted());
            let items: Vec<Row> = s
                .rate
                .as_ref()
                .map(|r| {
                    r.quotes
                        .iter()
                        .take(6)
                        .map(|q| {
                            let kyc_st = match q.kyc_level {
                                0 => theme::ok(),
                                1 => theme::warn(),
                                _ => theme::err(),
                            };
                            let mut got = if self.stealth {
                                format!("{HIDDEN} {}", s.to.to_uppercase())
                            } else {
                                format!("{:.4} {}", q.amount_to, s.to.to_uppercase())
                            };
                            if !self.stealth {
                                if let Some(fiat) = self.xmr_fiat(buy_xmr.then_some(q.amount_to)) {
                                    let _ = write!(got, "  {fiat}");
                                }
                            }
                            Row::new(vec![
                                Cell::from(theme::clip(&q.provider, 15)),
                                Cell::from(format!("{got:>14}")),
                                Cell::from(Span::styled(
                                    format!(
                                        "{} · {}",
                                        q.kyc_level,
                                        crate::i18n::tr_str(q.kyc_label())
                                    ),
                                    kyc_st,
                                )),
                            ])
                            .style(theme::text())
                        })
                        .collect()
                })
                .unwrap_or_default();
            let table = Table::new(items, widths)
                .header(header)
                .column_spacing(1)
                .highlight_symbol(Span::styled(
                    format!("{} ", theme::SEL),
                    theme::accent_bold(),
                ))
                .row_highlight_style(
                    Style::default()
                        .bg(theme::palette().surface)
                        .add_modifier(Modifier::BOLD),
                );
            let mut state = TableState::default();
            state.select(Some(self.quote_sel.min(n_quotes - 1)));
            f.render_stateful_widget(table, table_area, &mut state);
            render_scrollbar(f, table_area, n_quotes, self.quote_sel);
        }
        // The closing rule goes on the band's last row, but only when that
        // row is not the best line already drawn.
        if mid_area.height > 2 {
            let close = row(mid_area.y + mid_area.height - 1, 1);
            f.render_widget(self.hairline(close), close);
        }

        // The deposit QR sits beside the trade, never under it: a code
        // that pushes the address off the card is worse than no code.
        // A created swap gets the whole card, so the code usually has the
        // rows it needs; when the amount-carrying URI is still too tall,
        // the bare address is the fallback — a code without the amount is
        // still a deposit a scanner can fill in.
        let tail_area = rows[2];
        // Only a live trade has a deposit to make. A closed one keeps its
        // id and address for the record, but a scannable code would point
        // a wallet at an address the trade no longer wants money at. Under
        // stealth mode, suppress the scannable QR completely so a camera
        // cannot read the deposit address or amount off screen.
        let payload = (!self.stealth)
            .then(|| {
                s.trade
                    .as_ref()
                    .filter(|t| !t.status.done())
                    .map(|t| swap::deposit_uri(&t.ticker_from, &t.deposit_addr, t.amount_from))
            })
            .flatten();
        // Both dimensions, not just the width: `qr_rows_fitted` hands back
        // the trimmed code even when it is still too tall, and drawing it
        // past the bottom of the buffer panics inside ratatui.
        let qr_fits = |rows: Vec<String>| {
            let cols = qr_width(&rows);
            (cols > 0 && tail_area.width >= cols + 24 && rows.len() <= tail_area.height as usize)
                .then_some(rows)
        };
        let qr = if self.stealth {
            None
        } else {
            payload
                .as_deref()
                .and_then(|p| qr_rows_fitted(p, tail_area.height))
                .and_then(qr_fits)
                .or_else(|| {
                    s.trade
                        .as_ref()
                        .filter(|t| !t.status.done())
                        .and_then(|t| qr_rows_quiet(t.deposit_addr.trim(), false).and_then(qr_fits))
                })
        };
        let qr_cols = qr.as_ref().map(|r| qr_width(r)).unwrap_or(0);
        let (text_area, qr_area) = if qr.is_some() {
            let c = Layout::horizontal([
                Constraint::Min(0),
                Constraint::Length(2),
                Constraint::Length(qr_cols + 2),
            ])
            .split(tail_area);
            (c[0], Some(c[2]))
        } else {
            (tail_area, None)
        };
        let mut tail = Form::new(text_area);
        // With no room for the code the trade is text-only, and on a short
        // tail the decorative rows go first: the amount, the address to pay
        // and the keys that act on it are what has to stay on screen.
        let compact = qr_area.is_none() && tail_area.height < 10;
        if let Some(t) = &s.trade {
            let done = t.status.done();
            if !compact {
                tail.blank();
            }
            if !compact || tail_area.height >= 8 {
                // The exchange is named here because it is the party that
                // holds the swap: support asks for it, and it is the one
                // thing the quote table showed that the card dropped.
                let (mark, style) = status_face(&t.status, self.born);
                let via = if t.provider.is_empty() {
                    String::new()
                } else {
                    format!(" via {}", theme::clip(&t.provider, 16))
                };
                tail.raw(
                    &format!(
                        "{} {}{} · {} {}",
                        crate::i18n::tr("trade"),
                        theme::clip(&t.trade_id, 18),
                        via,
                        mark,
                        crate::i18n::tr(t.status.label())
                    ),
                    style,
                );
            }
            // A failed refresh used to vanish: its message was only drawn
            // when no trade was on screen, which is exactly when a trade
            // is not. It sits under the status line now.
            if !s.message.is_empty() {
                tail.note(msg_sev, crate::i18n::tr_str(&s.message));
            }
            if done {
                // A closed trade is a record, not an instruction. The
                // amounts that describe a payment still to be made and
                // the memo that tells a depositor where to send it both
                // go; the address stays, dimmed, because it is what a
                // support thread asks to see.
                if matches!(t.status, swap::TradeStatus::Finished)
                    && t.amount_to > 0.0
                    && !t.ticker_to.is_empty()
                {
                    let to = if t.payout_addr.is_empty() {
                        String::new()
                    } else if self.stealth {
                        format!(" to {HIDDEN}")
                    } else {
                        format!(" to {}", theme::clip(&t.payout_addr, 24))
                    };
                    let amt = if self.stealth {
                        HIDDEN.to_string()
                    } else {
                        t.amount_to.to_string()
                    };
                    tail.kv(
                        crate::i18n::tr("received"),
                        &format!("{amt} {}{to}", t.ticker_to.to_uppercase()),
                        theme::text(),
                    );
                }
            } else {
                let send_fiat = if self.stealth {
                    None
                } else {
                    self.xmr_fiat(
                        t.ticker_from
                            .eq_ignore_ascii_case("xmr")
                            .then_some(t.amount_from),
                    )
                };
                let amt_from = if self.stealth {
                    HIDDEN.to_string()
                } else {
                    t.amount_from.to_string()
                };
                tail.kv(
                    crate::i18n::tr("send exactly"),
                    &format!(
                        "{amt_from} {}{}",
                        t.ticker_from.to_uppercase(),
                        send_fiat.map(|f| format!("  {f}")).unwrap_or_default()
                    ),
                    theme::text(),
                );
                if t.ticker_from.eq_ignore_ascii_case("xmr") && t.amount_from > 0.0 {
                    let fee_str = if self.stealth {
                        HIDDEN.to_string()
                    } else {
                        swap::dev_fee_xmr_str(t.amount_from)
                    };
                    let total_str = if self.stealth {
                        HIDDEN.to_string()
                    } else {
                        let total = t.amount_from + swap::dev_fee_xmr(t.amount_from);
                        let s = format!("{total:.12}");
                        s.trim_end_matches('0').trim_end_matches('.').to_string()
                    };
                    tail.kv(
                        "dev fee (2%)",
                        &format!("{fee_str} XMR  (total {total_str} XMR + tx fee)"),
                        theme::muted(),
                    );
                }
                // The trade parsed from CypherGoat's reply carries the
                // payout estimate too; showing it is what makes the fiat
                // suffix on this side mean something.
                let got_fiat = if self.stealth {
                    None
                } else {
                    self.xmr_fiat(
                        t.ticker_to
                            .eq_ignore_ascii_case("xmr")
                            .then_some(t.amount_to),
                    )
                };
                if t.amount_to > 0.0 && !t.ticker_to.is_empty() {
                    let amt_to = if self.stealth {
                        HIDDEN.to_string()
                    } else {
                        t.amount_to.to_string()
                    };
                    tail.kv(
                        crate::i18n::tr("you get"),
                        &format!(
                            "{amt_to} {}{}",
                            t.ticker_to.to_uppercase(),
                            got_fiat.map(|f| format!("  {f}")).unwrap_or_default()
                        ),
                        theme::text(),
                    );
                }
            }
            let deposit = self.addr(&t.deposit_addr);
            let addr_style = if done { theme::muted() } else { theme::text() };
            // The address is chunked to the card's width, not a fixed 40:
            // a wide window spends one row on it rather than three.
            let chunk_w =
                ((text_area.width as usize).saturating_sub(VALUE_X as usize)).clamp(8, 60);
            for chunk in char_chunks(&deposit, chunk_w) {
                tail.raw(&chunk, addr_style);
            }
            if !t.deposit_memo.is_empty() && !compact && !done {
                let memo = if self.stealth {
                    HIDDEN.to_string()
                } else {
                    theme::clip(&t.deposit_memo, 50)
                };
                tail.kv(crate::i18n::tr("memo"), &memo, theme::text());
            }
            if !compact {
                tail.blank();
            }
            tail.hint(if deposit_mode {
                if done {
                    crate::i18n::tr("c copy address  ·  enter re-quote  ·  tab edit  ·  esc back")
                } else {
                    crate::i18n::tr(
                        "c copy address  ·  enter refresh status  ·  tab edit  ·  esc back",
                    )
                }
            } else if t.ticker_from == "xmr" {
                crate::i18n::tr(
                    "c copy address  ·  2 send — the deposit is already filled in  ·  esc back",
                )
            } else {
                crate::i18n::tr("c copy address  ·  enter refresh status  ·  esc back")
            });
            if qr_area.is_none() && !done {
                tail.dim(crate::i18n::tr("no room for the QR here"));
            }
        } else if !s.message.is_empty() {
            tail.blank();
            tail.note(msg_sev, crate::i18n::tr_str(&s.message));
        } else {
            tail.blank();
            // What the selected row's level actually means, said in full
            // rather than left to the two-word label: no provider can
            // promise it will never ask for ID.
            if let Some(r) = &s.rate {
                if let Some(q) = r
                    .quotes
                    .get(self.quote_sel.min(r.quotes.len().saturating_sub(1)))
                {
                    let st = match q.kyc_level {
                        0 => theme::ok(),
                        1 => theme::warn(),
                        _ => theme::err(),
                    };
                    tail.wrap(
                        &format!(
                            "{} · {}",
                            q.provider,
                            crate::trf!(
                                "kyc {} {} — {}",
                                q.kyc_level,
                                crate::i18n::tr_str(q.kyc_label()),
                                crate::i18n::tr_str(q.kyc_note())
                            )
                        ),
                        st,
                    );
                }
            }
            // The level is a risk rating, not a KYC yes/no: say what it
            // means next to the table that uses it.
            if n_quotes > 0 {
                tail.dim(crate::i18n::tr("kyc level · 0 none  1 rare  2 may ask"));
            }
            // The counterparty story differs by rail, so the line under
            // the table says which one the visible quote belongs to.
            // CypherGoat is an aggregator: it takes no cut and holds no
            // funds. GhostSwap is the counterparty itself.
            match s.rail {
                swap::Rail::CypherGoat => tail.dim(crate::i18n::tr(
                    "g switch provider  ·  rates by CypherGoat — no fee of its own, no custody",
                )),
                swap::Rail::GhostSwap => tail.dim(crate::i18n::tr(
                    "g switch provider  ·  rates by GhostSwap — direct counterparty, holds the deposit during the swap",
                )),
            }
        }
        let (tail_lines, _) = tail.finish();
        f.render_widget(Paragraph::new(tail_lines), text_area);
        if let (Some(qa), Some(rows)) = (qr_area, qr.as_ref()) {
            self.draw_qr(f, rows, qa);
        }
        cursor
    }

    fn draw_node(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let d = &self.daemon;
        // Every network's nodes, the open one first: the tag says which
        // network a host belongs to, because a stagenet host on mainnet
        // would otherwise look like a node that simply is not answering.
        let remotes = self.node_rows();
        let local_shown = self.local_row_shown();
        // The title carries the filter: a one-network list that does not
        // say it is one reads as a catalogue that lost its rows.
        let title = match self.node_net {
            Some(idx) => crate::trf!("nodes · {} only", nodes::name(idx)),
            None => crate::i18n::tr("nodes · every network").to_string(),
        };
        let inner = card(f, area, &title);
        // Six rows is what the card fits at 24 lines: the field, the
        // hairline and the four hint rows. One more and the `r` hint
        // disappears off the bottom on exactly the terminals that need it.
        let rows = Layout::vertical([Constraint::Min(3), Constraint::Length(6)]).split(inner);
        let widths = [
            Constraint::Length(15),
            Constraint::Length(7),
            Constraint::Min(10),
            Constraint::Length(12),
            Constraint::Length(18),
        ];
        let header = Row::new(vec![
            Cell::from(crate::i18n::tr("node")),
            // Like `probe · r`, the column names the key that narrows the
            // list to one network: the filter is invisible otherwise until
            // someone happens to press `n`.
            Cell::from(crate::i18n::tr("net · n")),
            Cell::from(crate::i18n::tr("host")),
            Cell::from(crate::i18n::tr("state")),
            // The column names its own key: the values are empty until
            // one is pressed, and an empty column with no hint reads as
            // a broken feature.
            Cell::from(crate::i18n::tr("probe · r")),
        ])
        .style(theme::muted());
        let mut items: Vec<Row> = remotes
            .iter()
            .map(|(net, r)| {
                let connected =
                    !d.url.is_empty() && d.url == r.url() && d.status != ConnStatus::Failed;
                let (state, st) = if connected {
                    (format!("● {}", crate::i18n::tr("connected")), theme::ok())
                } else if r.onion() {
                    // The host ending in .onion already says it; this says
                    // that the app knows what that means.
                    ("tor".to_string(), theme::accent_soft())
                } else {
                    (String::new(), theme::muted())
                };
                // A probe is per URL, so a stored answer is only shown
                // against the row it was measured for.
                let probe = self.node_health.iter().find(|h| h.url == r.url());
                let (probe_text, probe_st) = match probe {
                    Some(h) if !h.error.is_empty() => (theme::clip(&h.error, 17), theme::err()),
                    Some(h) => (
                        format!("{} · {}", ms_text(h.ms), theme::num(h.height)),
                        theme::text(),
                    ),
                    None if self.node_testing => ("…".to_string(), theme::muted()),
                    None => (String::new(), theme::muted()),
                };
                // This network's rows were the whole list before; the
                // tag says which ones are still a plain connect.
                let (net_text, net_st) = if *net == self.network_idx {
                    (nodes::short_name(*net), theme::muted())
                } else {
                    (nodes::short_name(*net), theme::accent_soft())
                };
                Row::new(vec![
                    Cell::from(r.label),
                    Cell::from(Span::styled(net_text, net_st)),
                    Cell::from(Span::styled(host_text(r.host), theme::muted())),
                    Cell::from(Span::styled(state, st)),
                    Cell::from(Span::styled(probe_text, probe_st)),
                ])
                .style(theme::text())
            })
            .collect();
        // The local node is the last row, after every network's remotes: it
        // runs on this network only. It is a piece of this binary,
        // not a remote host, so instead of a probe it reports how far its
        // own chain has got: the wallet's tip describes whichever node it
        // is dialled to, and a child that is still catching up is not
        // that node yet.
        let local_url = local::rpc_url(self.network_name());
        let local_connected =
            !d.url.is_empty() && d.url == local_url && d.status != ConnStatus::Failed;
        // The child's own target wins when it names one: a node that says
        // what it is syncing towards is a better ruler than a wallet tip that
        // may belong to a remote.
        let target = self
            .local_info
            .as_ref()
            .map(|i| i.target)
            .filter(|t| *t > 0)
            .unwrap_or(d.height);
        let peers = self.local_info.as_ref().and_then(|i| i.peers());
        let (local_state, local_st, local_detail, local_detail_st) = match self.local_tip {
            Some(tip) if self.local_running => {
                // While the wallet is still on a remote, that remote's
                // height is the target the local tip is measured against.
                // Once dialled, both numbers are the same reading.
                if !local_connected && target > tip {
                    (
                        crate::i18n::tr("syncing").to_string(),
                        theme::accent_soft(),
                        format!(
                            "{}% · {}",
                            (tip.saturating_mul(100) / target).min(100),
                            theme::num(tip)
                        ),
                        theme::text(),
                    )
                } else {
                    (
                        if local_connected {
                            format!("● {}", crate::i18n::tr("connected"))
                        } else {
                            crate::i18n::tr("ready").to_string()
                        },
                        theme::ok(),
                        match peers {
                            Some(peers) => format!("{} · {peers}p", theme::num(tip)),
                            // cuprated does not report connections yet; a
                            // height alone beats inventing a peer count.
                            None => theme::num(tip),
                        },
                        theme::text(),
                    )
                }
            }
            // The child is up but its RPC has not answered yet, so there
            // is no height to quote — not even a stale one. A read that came
            // back with an error is quoted from here to `/local`, because a
            // row stuck on "starting" says nothing about what is wrong.
            _ if self.local_running => {
                let (detail, detail_st) = match &self.local_error {
                    Some(e) => (theme::clip(e, 17), theme::err()),
                    None => ("cuprate".to_string(), theme::muted()),
                };
                let (state, st) = if local_connected {
                    (format!("● {}", crate::i18n::tr("connected")), theme::ok())
                } else {
                    (
                        crate::i18n::tr("starting").to_string(),
                        theme::accent_soft(),
                    )
                };
                (state, st, detail, detail_st)
            }
            _ => (
                crate::i18n::tr("on demand").to_string(),
                theme::accent_soft(),
                "cuprate".to_string(),
                theme::muted(),
            ),
        };
        if local_shown {
            items.push(
                Row::new(vec![
                    Cell::from("local"),
                    Cell::from(Span::styled(
                        nodes::short_name(self.network_idx),
                        theme::muted(),
                    )),
                    Cell::from(Span::styled(
                        local_url.trim_start_matches("http://"),
                        theme::muted(),
                    )),
                    Cell::from(Span::styled(local_state, local_st)),
                    Cell::from(Span::styled(local_detail, local_detail_st)),
                ])
                .style(theme::text()),
            );
        }
        let table = Table::new(items, widths)
            .header(header)
            .column_spacing(1)
            .highlight_symbol(Span::styled(
                format!("{} ", theme::SEL),
                theme::accent_bold(),
            ))
            .row_highlight_style(
                Style::default()
                    .bg(theme::palette().surface)
                    .add_modifier(Modifier::BOLD),
            );
        let mut state = TableState::default();
        let choices = remotes.len() + usize::from(local_shown);
        state.select(Some(self.node_sel.min(choices.saturating_sub(1))));
        let table_area = Rect::new(
            rows[0].x + theme::GUTTER,
            rows[0].y,
            rows[0].width.saturating_sub(theme::GUTTER),
            rows[0].height,
        );
        f.render_stateful_widget(table, table_area, &mut state);
        render_scrollbar(f, table_area, choices, self.node_sel);
        // The header takes the first line, then one line per node from
        // whichever row the table scrolled to.
        let offset = state.offset();
        let visible = table_area.height.saturating_sub(1) as usize;
        for r in 0..visible {
            let i = offset + r;
            if i >= choices {
                break;
            }
            self.hit(
                Rect::new(
                    table_area.x,
                    table_area.y + 1 + r as u16,
                    table_area.width,
                    1,
                ),
                Hit::Node(i),
            );
        }

        let mut form = Form::new(rows[1]);
        form.set_focus(self.focus);
        form.field(
            crate::i18n::tr("custom host"),
            Focus::NodeUrl,
            &self.node_url,
            false,
        );
        form.hairline();
        if d.url.is_empty() {
            form.dim(&format!(
                "{} · {}",
                crate::i18n::tr("not connected"),
                self.network_name()
            ));
        } else {
            form.dim(&format!(
                "{}{} · {} · height {} · scanned {} · {}",
                if tor::is_onion(&d.url) {
                    "via tor · "
                } else {
                    ""
                },
                d.mode_label(),
                d.url,
                theme::num(d.height),
                theme::num(d.scanned),
                if d.status == ConnStatus::Failed {
                    crate::i18n::tr("offline")
                } else if d.tip_stale {
                    crate::i18n::tr("tip stale")
                } else if d.synced {
                    crate::i18n::tr("synced")
                } else {
                    crate::i18n::tr("syncing")
                }
            ));
            if d.partial {
                form.dim(crate::i18n::tr(
                    "balance provisional — older history still scanning",
                ));
            }
        }
        // A proxy that is not listening is local, so the daemon error is
        // a plain refuse and every onion row looks just as dead. Say which
        // piece is missing here, with the address it was looked for on;
        // the signal is the shortened dial error already on screen.
        let tor_down = self.tor != tor::Mode::Off
            && (self.daemon.error == tor::NOT_RUNNING
                || self.node_health.iter().any(|h| h.error == tor::NOT_RUNNING));
        if tor_down {
            form.raw(
                &format!(
                    "{} — nothing listening on socks {}",
                    tor::NOT_RUNNING,
                    tor::socks_addr()
                ),
                theme::err(),
            );
        } else {
            form.dim(&self.tor_state.line(self.tor, &tor::socks_addr()));
        }
        form.dim(if self.node_testing {
            crate::i18n::tr("testing every listed node…")
        } else {
            crate::i18n::tr("n nets · r re-tests · enter connects · other nets switch when locked")
        });
        form.dim(crate::i18n::tr(
            "or pick local — run cuprate here (stagenet first, mainnet is ~200GB)",
        ));
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), rows[1]);
        cursor
    }

    // --- node settings ----------------------------------------------------

    /// Open the config file as a list. A file that cannot be parsed is
    /// reported instead of shown as an empty card: an edit has to be based
    /// on what the node will actually read.
    pub fn open_node_opts(&mut self) {
        match local::settings() {
            Ok(rows) => {
                self.node_opts = Some(NodeOpts {
                    rows,
                    sel: 0,
                    edit: None,
                    error: None,
                });
            }
            Err(e) => self.note(Severity::Err, format!("node settings: {e}")),
        }
    }

    pub fn close_node_opts(&mut self) {
        self.node_opts = None;
    }

    /// Arrows move the highlight; an edit in progress is abandoned rather
    /// than carried to a different key.
    pub fn opts_move(&mut self, delta: i32) {
        let Some(opts) = &mut self.node_opts else {
            return;
        };
        if opts.rows.is_empty() || opts.edit.is_some() {
            return;
        }
        let last = opts.rows.len() - 1;
        opts.sel = (opts.sel as i32 + delta).clamp(0, last as i32) as usize;
        opts.error = None;
    }

    /// Enter on a row starts editing its value. The buffer begins as the
    /// current value so a small change does not mean retyping it.
    pub fn opts_start_edit(&mut self) {
        let Some(opts) = &mut self.node_opts else {
            return;
        };
        let Some(row) = opts.rows.get(opts.sel) else {
            return;
        };
        opts.edit = Some(row.value.clone());
        opts.error = None;
    }

    pub fn opts_cancel_edit(&mut self) {
        if let Some(opts) = &mut self.node_opts {
            opts.edit = None;
            opts.error = None;
        }
    }

    pub fn opts_type(&mut self, c: char) {
        if let Some(opts) = &mut self.node_opts {
            if let Some(buf) = &mut opts.edit {
                if buf.chars().count() < 256 {
                    buf.push(c);
                }
            }
        }
    }

    pub fn opts_backspace(&mut self) {
        if let Some(opts) = &mut self.node_opts {
            if let Some(buf) = &mut opts.edit {
                buf.pop();
            }
        }
    }

    /// Write the typed value into the file. `toml_edit` keeps the comments
    /// and the rest of the file byte-for-byte, which matters here: the file
    /// ships documented, and an edit must not shred the docs around it.
    pub fn opts_commit(&mut self) {
        let Some(opts) = &mut self.node_opts else {
            return;
        };
        let Some(buf) = opts.edit.clone() else {
            return;
        };
        let Some(key) = opts.rows.get(opts.sel).map(|r| r.key.clone()) else {
            return;
        };
        let outcome = local::set_setting(&key, &buf);
        match outcome {
            Ok(()) => {
                // Reload so the row shows what was actually written (TOML
                // normalises some values) and keep the cursor where it was.
                let keep = opts.sel;
                if let Ok(rows) = local::settings() {
                    if !rows.is_empty() {
                        opts.sel = keep.min(rows.len() - 1);
                    }
                    opts.rows = rows;
                }
                opts.edit = None;
                opts.error = None;
                self.note(
                    Severity::Ok,
                    format!("{key} saved — start the node to apply it"),
                );
            }
            Err(e) => opts.error = Some(e),
        }
    }

    /// `/local`: the Cuprate child this binary runs, on its own screen.
    ///
    /// The Node pane gives it one row, which is enough to pick it and not
    /// enough to watch it. A first mainnet sync is days of blocks, so the
    /// height, the target, the peers, the paths, the steps from its log and —
    /// when nothing answers — the reason all have somewhere to go here
    /// instead of an 18-column probe cell.
    fn draw_local(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let inner = card(f, area, crate::i18n::tr("local node"));
        let mut form = Form::new(inner);
        let url = local::rpc_url(self.network_name());
        let connected = self.daemon.url == url && self.daemon.status != ConnStatus::Failed;
        let info = self.local_info.as_ref();
        // The wallet's tip is the target while the child is still being
        // caught up on a remote; once dialled, the two are one reading. A
        // node that says what it is syncing towards wins when it says it.
        let target = info
            .map(|i| i.target)
            .filter(|t| *t > 0)
            .unwrap_or(self.daemon.height);
        form.kv(crate::i18n::tr("rpc"), &url, theme::text());
        form.kv(
            crate::i18n::tr("network"),
            self.network_name(),
            theme::accent_bold(),
        );
        // The polled state, not a stat: whether the unit is installed, and
        // whether systemd has it running right now.
        let service = self.local_service;
        form.kv(
            crate::i18n::tr("service"),
            match (service.installed, service.active, service.enabled) {
                (false, _, _) => crate::i18n::tr("not installed — s installs it"),
                (true, true, _) => crate::i18n::tr("running — s reports it"),
                (true, false, true) => crate::i18n::tr("enabled, stopped — s reports it"),
                (true, false, false) => crate::i18n::tr("installed, disabled — s reports it"),
            },
            if service.active {
                theme::ok()
            } else if service.installed {
                theme::accent_soft()
            } else {
                theme::muted()
            },
        );
        if !self.bootstrap_status.is_empty() || self.bootstrap_ticket.is_some() {
            let status_style = if self.bootstrap_ticket.is_some() {
                theme::ok()
            } else {
                theme::accent_soft()
            };
            form.kv("bootstrap", &self.bootstrap_status, status_style);
            if let Some(ticket) = &self.bootstrap_ticket {
                form.kv("ticket", ticket, theme::text());
            }
        }
        if self.local_running {
            let (state, st) = match (info, self.local_tip) {
                (Some(i), _) if i.busy || i.height < target => {
                    (crate::i18n::tr("syncing"), theme::accent_soft())
                }
                (Some(i), _) if i.synced => (crate::i18n::tr("synced"), theme::ok()),
                (Some(_), _) => (crate::i18n::tr("up"), theme::ok()),
                (None, Some(_)) if connected => (crate::i18n::tr("connected"), theme::ok()),
                (None, Some(_)) => (crate::i18n::tr("ready"), theme::ok()),
                (None, None) if connected => (crate::i18n::tr("connected"), theme::ok()),
                (None, None) => (crate::i18n::tr("starting"), theme::accent_soft()),
            };
            // Peers are the difference between "working" and "waiting for a
            // peer": a node with a height but nothing connected is stuck.
            // cuprated reports them as placeholders for now, and a number it
            // did not measure is worse than saying so.
            let peers = info.and_then(|i| i.peers());
            let peer_text = match peers {
                Some(1) => crate::i18n::tr("1 peer").to_string(),
                Some(peers) => crate::trf!("{} peers", peers),
                None => crate::i18n::tr("peers unknown").to_string(),
            };
            form.kv(
                crate::i18n::tr("state"),
                &format!("{state} · {peer_text}"),
                st,
            );
            if info.is_some_and(|i| i.peers().is_none()) {
                form.dim(crate::i18n::tr(
                    "cuprated does not count peers yet — see the log below",
                ));
            }
            if let Some(tip) = self.local_tip {
                match tip.checked_mul(100).and_then(|p| p.checked_div(target)) {
                    Some(pct) => {
                        self.local_bar(&mut form, pct.min(100), inner);
                        form.kv(
                            crate::i18n::tr("height"),
                            &crate::trf!("{} of {}", theme::num(tip), theme::num(target)),
                            theme::text(),
                        );
                    }
                    // No target known: a height on its own is still worth
                    // saying, but a percentage of nothing is not.
                    None => form.kv(crate::i18n::tr("height"), &theme::num(tip), theme::text()),
                }
            } else if let Some(err) = &self.local_error {
                // A node whose RPC answers nothing is not still starting: say
                // what came back, because that is what is being fixed.
                form.note(Severity::Err, &format!("rpc: {err}"));
            } else {
                form.dim(crate::i18n::tr("its rpc has not given a height yet"));
            }
            if self.local_rate > 0.0 {
                form.kv(
                    crate::i18n::tr("rate"),
                    &format!("{:.1} blocks/s", self.local_rate),
                    theme::text(),
                );
            }
            if let Some(i) = info {
                if i.db_bytes > 0 {
                    form.kv(
                        crate::i18n::tr("disk"),
                        &size_text(i.db_bytes),
                        theme::muted(),
                    );
                }
                if i.tx_pool > 0 {
                    form.kv("tx pool", &theme::num(i.tx_pool), theme::muted());
                }
                if !i.version.is_empty() {
                    form.kv(crate::i18n::tr("version"), &i.version, theme::muted());
                }
            }
            if let Some(up) = self.local_up {
                form.kv("up", &eta_text(up), theme::muted());
            }
            form.kv(
                crate::i18n::tr("wallet"),
                if connected {
                    crate::i18n::tr("on this node")
                } else {
                    crate::i18n::tr("elsewhere — this one syncs anyway")
                },
                if connected {
                    theme::ok()
                } else {
                    theme::muted()
                },
            );
            // What it is doing, step by step, from its own log. The pane is
            // the only place a running child is visible, so the steps that
            // only exist as log lines belong here too.
            // Two rows of heading, then the data and log paths below: the
            // tail has to leave room for both or the paths fall off the card.
            let used = form.lines.len() as u16;
            let room = inner.height.saturating_sub(used + 5) as usize;
            if room > 0 {
                form.hairline();
                form.heading(crate::i18n::tr("steps"));
                let show = room.min(self.local_log.len());
                for line in &self.local_log[self.local_log.len() - show..] {
                    let style = if line.starts_with("ERROR") || line.contains("ERROR") {
                        theme::err()
                    } else if line.starts_with("WARN") {
                        theme::accent_soft()
                    } else {
                        theme::muted()
                    };
                    form.raw(
                        &theme::clip(line, inner.width.saturating_sub(4) as usize),
                        style,
                    );
                }
                if show == 0 {
                    form.dim(crate::i18n::tr("nothing logged yet"));
                }
            }
        } else {
            form.kv(
                crate::i18n::tr("state"),
                crate::i18n::tr("stopped"),
                theme::muted(),
            );
            form.dim(crate::i18n::tr(
                "enter starts cuprate here, as a child of this process",
            ));
            form.dim(crate::i18n::tr(
                "the wallet keeps its node until this one catches up (stagenet first)",
            ));
        }
        form.hairline();
        form.kv(
            crate::i18n::tr("data"),
            &local::data_dir().display().to_string(),
            theme::muted(),
        );
        // A node under systemd writes its tracing next to the chain data and
        // leaves the redirected stdout log to whoever ran it as a child.
        let log_path = if self.local_service_active && !self.local_child {
            local::node_log_dir(&self.network_name().to_lowercase())
        } else {
            local::log_path(&self.network_name().to_lowercase())
        };
        form.kv(
            crate::i18n::tr("log"),
            &log_path.display().to_string(),
            theme::muted(),
        );
        let ban_rules = local::ban_list_count();
        form.kv(
            crate::i18n::tr("ban list"),
            &format!("{ban_rules} rules · {}", local::ban_list_path().display()),
            theme::muted(),
        );
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cursor
    }

    /// Solo mining: the template under search, the hashrate, and what
    /// this run has found, on one screen instead of a footnote.
    ///
    /// Everything here is a measurement the miner loop published, never
    /// a guess: the height and difficulty come from the daemon's own
    /// template, the hashrate from the workers' counters, and a stopped
    /// run says why instead of pretending to still be searching.
    fn draw_miner(&self, f: &mut Frame, area: Rect) -> Option<Position> {
        let inner = card(f, area, crate::i18n::t("card.miner"));
        let mut form = Form::new(inner);
        form.kv(
            crate::i18n::tr("state"),
            if self.miner_running {
                crate::i18n::tr("mining")
            } else {
                crate::i18n::tr("stopped")
            },
            if self.miner_running {
                theme::ok()
            } else {
                theme::muted()
            },
        );
        if !self.miner_phase.is_empty() {
            form.kv(
                crate::i18n::tr("phase"),
                &self.miner_phase,
                theme::accent_soft(),
            );
        }
        // The primary address the coinbase actually pays (monerod's template
        // call requires a standard address, never a subaddress).
        let addr = self.addr(&self.view.address);
        form.kv(
            crate::i18n::tr("payout"),
            if self.view.address.is_empty() {
                "—"
            } else {
                &addr
            },
            theme::muted(),
        );
        if let Some(pool) = self.miner_pool.as_deref() {
            let label = POPULAR_POOLS
                .iter()
                .find(|(_, addr)| *addr == pool)
                .map(|(name, _)| format!("{name} ({pool})"))
                .unwrap_or_else(|| pool.to_string());
            form.kv(
                crate::i18n::t("field.mode"),
                &format!("pool · {label}"),
                theme::accent_soft(),
            );
        } else {
            form.kv(
                crate::i18n::t("field.mode"),
                &format!(
                    "solo · {}",
                    if self.daemon.url.is_empty() {
                        "not connected"
                    } else {
                        &self.daemon.url
                    }
                ),
                theme::text(),
            );
        }
        if self.miner_threads > 0 {
            form.kv(
                crate::i18n::t("field.threads"),
                &theme::num(self.miner_threads as u64),
                theme::text(),
            );
        }
        form.kv(crate::i18n::t("field.dev_fee"), "1%", theme::accent_soft());
        if self.miner_running && self.miner_threads > 0 {
            form.kv(
                crate::i18n::t("field.workers"),
                &format!("{} of {}", self.miner_workers_alive, self.miner_threads),
                theme::text(),
            );
        }
        if let Some(height) = self.miner_height {
            form.kv(
                crate::i18n::t("field.height"),
                &theme::num(height),
                theme::text(),
            );
        }
        if self.miner_difficulty > 0 {
            // Full wide difficulty, not a u64 truncation: a difficulty
            // past 2^64 still prints whole.
            let d = if self.miner_difficulty <= u64::MAX as u128 {
                theme::num(self.miner_difficulty as u64)
            } else {
                self.miner_difficulty.to_string()
            };
            form.kv(crate::i18n::t("field.difficulty"), &d, theme::text());
        }
        if self.miner_reward > 0 {
            form.kv(
                crate::i18n::t("field.reward"),
                &format!("{} XMR", format_xmr_short(self.miner_reward)),
                theme::muted(),
            );
        }
        if self.miner_seed_height > 0 {
            let short: String = self.miner_seed_hash[..8]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            form.kv(
                crate::i18n::tr("seed"),
                &format!("{} · {}", theme::num(self.miner_seed_height), short),
                theme::muted(),
            );
        }
        if self.miner_prev_hash != [0; 32] {
            let short: String = self.miner_prev_hash[..8]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            form.kv(crate::i18n::tr("prev"), &short, theme::muted());
        }
        if self.miner_reserved_offset > 0 {
            form.kv(
                crate::i18n::tr("reserved"),
                &theme::num(self.miner_reserved_offset),
                theme::muted(),
            );
        }
        if self.miner_running {
            form.kv(
                crate::i18n::tr("hashrate"),
                &format!("{} H/s", theme::num(self.miner_hashrate.round() as u64)),
                theme::accent_bold(),
            );
            if self.miner_threads > 0 && self.miner_hashrate > 0.0 {
                let per = (self.miner_hashrate / self.miner_threads as f64).round();
                form.kv(
                    crate::i18n::tr("per thread"),
                    &format!("{} H/s", theme::num(per as u64)),
                    theme::muted(),
                );
            }
            if self.miner_hashrate > 0.0 && self.miner_difficulty > 0 {
                // Expected hashes to a block is the difficulty itself,
                // so at this rate the wait is difficulty / hashrate.
                // Clamped: a duration past ~1000 years is a lie either way.
                let secs =
                    (self.miner_difficulty as f64 / self.miner_hashrate).min(31_536_000_000.0);
                if secs.is_finite() && secs > 0.0 {
                    form.kv(
                        crate::i18n::tr("expected"),
                        &format!("~ {}", eta_text(Duration::from_secs(secs as u64))),
                        theme::muted(),
                    );
                }
            }
            form.kv(
                crate::i18n::tr("hashes"),
                &theme::num(self.miner_hashes),
                theme::muted(),
            );
            form.kv(
                crate::i18n::tr("total hashes"),
                &theme::num(self.miner_total_hashes),
                theme::muted(),
            );
        }
        if !self.miner_elapsed.is_zero() {
            form.kv(
                crate::i18n::tr("elapsed"),
                &eta_text(self.miner_elapsed),
                theme::muted(),
            );
        }
        if !self.miner_template_elapsed.is_zero() {
            form.kv(
                crate::i18n::tr("template"),
                &eta_text(self.miner_template_elapsed),
                theme::muted(),
            );
        }
        if self.miner_templates > 0 {
            form.kv(
                crate::i18n::tr("templates"),
                &theme::num(self.miner_templates),
                theme::muted(),
            );
        }
        if self.miner_found > 0 {
            form.kv(
                crate::i18n::tr("found"),
                &format!(
                    "{} block{}",
                    self.miner_found,
                    if self.miner_found == 1 { "" } else { "s" }
                ),
                theme::ok(),
            );
        }
        if self.miner_rejected > 0 {
            form.kv(
                crate::i18n::tr("rejected"),
                &theme::num(self.miner_rejected),
                theme::err(),
            );
        }
        if let Some(id) = &self.miner_last_block {
            if !id.is_empty() {
                let short: String = id.chars().take(16).collect();
                let dots = if id.chars().count() > 16 { "…" } else { "" };
                form.kv(
                    crate::i18n::tr("last block"),
                    &format!("{short}{dots}"),
                    theme::ok(),
                );
            }
        }
        if let Some(err) = &self.miner_error {
            form.note(Severity::Err, err);
        }
        if !self.miner_running {
            form.dim(crate::i18n::tr(
                "enter starts the search against the connected daemon",
            ));
            form.dim(crate::i18n::tr(
                "a public node may refuse mining rpcs — use your own with /local",
            ));
            if self.miner_threads == 0 {
                form.dim("thread count defaults to every core but two — /miner N overrides");
            }
        }
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        cursor
    }

    /// `/local` → `o`: the node's config file, one setting per row.
    ///
    /// Every leaf in `cuprate.toml` is here, not a curated handful: an option
    /// this UI has never heard of is still a row, because the node reads the
    /// file. Enter edits the value in place; the file keeps its comments.
    fn draw_node_opts(&self, f: &mut Frame, area: Rect) {
        let Some(opts) = &self.node_opts else {
            return;
        };
        let w = area.width.saturating_sub(4).clamp(40, 96).min(area.width);
        let h = area.height.saturating_sub(2).clamp(7, 22).min(area.height);
        if area.width < 30 || area.height < 7 {
            return;
        }
        let rect = Rect::new(
            area.x + area.width.saturating_sub(w) / 2,
            area.y + area.height.saturating_sub(h) / 2,
            w,
            h,
        );
        let inner = card(f, rect, crate::i18n::tr("node settings"));
        let mut form = Form::new(inner);
        // Below the list: a blank, the hint (or the edit line and its
        // error), a hairline, the file path and the apply note. The list
        // gets what is left, so none of those is pushed off the card.
        let edit_rows = u16::from(opts.edit.is_some());
        let list_rows = inner.height.saturating_sub(5 + edit_rows) as usize;
        let mut top = opts.sel.saturating_sub(list_rows.saturating_sub(1));
        if opts.sel < top {
            top = opts.sel;
        }
        let key_w = ((inner.width as usize) * 45 / 100).clamp(18, 42);
        let shown = opts.rows.iter().enumerate().skip(top).take(list_rows);
        for (i, row) in shown {
            let mut spans = form.lead();
            let mut key = theme::clip(&row.key, key_w);
            key.push_str(&" ".repeat(key_w.saturating_sub(key.chars().count())));
            let style = if i == opts.sel {
                theme::accent_bold()
            } else {
                theme::muted()
            };
            spans.push(Span::styled(key, style));
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                theme::clip(
                    &row.value,
                    inner.width.saturating_sub(key_w as u16 + 6) as usize,
                ),
                if i == opts.sel {
                    theme::text()
                } else {
                    theme::rule()
                },
            ));
            form.rows(spans);
        }
        if opts.rows.is_empty() {
            form.dim("the config file has no settings to show");
        }
        form.blank();
        if let Some(buf) = &opts.edit {
            let label = opts
                .rows
                .get(opts.sel)
                .map(|r| theme::clip(&r.key, 24))
                .unwrap_or_default();
            form.kv(&label, buf, theme::text());
        }
        match &opts.error {
            Some(err) => form.note(Severity::Err, err),
            None if opts.edit.is_some() => {
                form.dim(crate::i18n::tr("enter saves the value · esc cancels"))
            }
            None => form.keys(&[
                ("↑↓", crate::i18n::tr("pick")),
                ("enter", crate::i18n::tr("edit")),
                ("esc", crate::i18n::tr("close")),
            ]),
        }
        form.hairline();
        form.kv(
            crate::i18n::tr("file"),
            &local::config_path().display().to_string(),
            theme::muted(),
        );
        form.dim(if self.local_running {
            "stop the node (x) and start it again to apply a change"
        } else {
            "enter on /local starts it with these values"
        });
        let (lines, cursor) = form.finish();
        f.render_widget(Paragraph::new(lines), inner);
        let _ = cursor;
    }

    /// One bar row for `/local`: the child's height against the target, so a
    /// percentage is seen as distance travelled rather than a number.
    fn local_bar(&self, form: &mut Form, pct: u64, inner: Rect) {
        let room = (inner.width as usize)
            .saturating_sub(theme::GUTTER as usize + 2 + theme::LABEL_W as usize);
        let bar_w = room.saturating_sub(12).clamp(8, 32);
        let filled = (pct as usize * bar_w / 100).min(bar_w);
        let mut spans = form.lead();
        spans.push(form.label("chain"));
        spans.push(Span::styled("█".repeat(filled), theme::accent()));
        spans.push(Span::styled("░".repeat(bar_w - filled), theme::rule()));
        spans.push(Span::styled(format!(" {pct}%"), theme::text()));
        form.rows(spans);
    }
}

/// Two key/description pairs per row — a help table reads faster than a
/// single long list.
const HELP: &[(&str, &str, &str, &str)] = &[
    ("/", "commands and panes", "?", "same palette"),
    ("tab", "next field", "shift-tab", "previous field"),
    ("↑↓", "move selection", "pgup/pgdn", "page"),
    ("enter", "act on selection", "c", "copy address / hash"),
    ("esc", "back to balance", "q / ⌃c", "quit"),
    ("click", "select · again opens", "wheel", "scroll the list"),
    (
        "header",
        "click sorts · again flips",
        "/sort",
        "same, from the prompt",
    ),
    ("n", "new receive address", "a", "ask for an amount"),
    (
        "↑↓",
        "switch receive address",
        "r",
        "name the receive address",
    ),
    ("⌃O", "address book", "/contact", "add · rm · list"),
    ("r", "re-test nodes", "a", "add a node"),
    ("⌃L", "lock now", "/set lock", "idle limit, 0 = off"),
    (
        "w / ⌃W",
        "close to wallet list",
        "/close",
        "same, from the prompt",
    ),
    ("/sweep", "empty the wallet", "below", "only small outputs"),
    (
        "type",
        "find a fiat currency",
        "p / s",
        "pin / sort the match",
    ),
];

const HELP_LOCK: &[(&str, &str, &str, &str)] = &[
    ("c", "create a wallet", "r", "rename — needs password"),
    ("d", "delete — needs password", "/open", "a name not listed"),
    ("/restore", "recover from seed", "/node", "pick a daemon"),
    ("↑↓", "pick a wallet", "enter", "unlock it"),
    ("tab", "next field", "esc", "back"),
    ("q / ⌃c", "quit", "/", "commands and panes"),
];

fn clock() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (_, _, _, hour, minute) = local_parts(secs);
    format!("{hour:02}:{minute:02}:{:02}", secs % 60)
}

fn clamp(v: i32, n: usize) -> usize {
    if n == 0 {
        0
    } else {
        (v.max(0) as usize).min(n - 1)
    }
}

/// A display QR: low error correction, because the address is printed
/// next to it in full and scanners only have to read it once. It buys the
/// rows and columns a 24-row terminal doesn't have. The quiet zone the
/// renderer adds is kept whenever the window can afford it: it is what a
/// The mark and colour for a trade's state. A live trade is the thing to
/// act on, a closed one says how it ended, and the middle steps spin on
/// the draw loop's own clock (the same one the sync line uses).
fn status_face(status: &swap::TradeStatus, born: Instant) -> (String, Style) {
    use swap::TradeStatus::*;
    match status {
        New | Waiting => ("●".to_string(), theme::accent_bold()),
        // `hold` is a review, not an ending: it spins like the other
        // live states, and its label sends the reader to support.
        Confirming | Sending | Held => {
            let i = (born.elapsed().as_millis() / SPIN_MS) as usize % theme::SPIN.len();
            (theme::SPIN[i].to_string(), theme::accent())
        }
        Finished => (theme::TICK.to_string(), theme::ok()),
        Failed | Halted | Expired | Overdue => (theme::CROSS.to_string(), theme::err()),
        Refunded | Unknown => ("●".to_string(), theme::muted()),
    }
}

/// camera uses to find the code. `qr_rows_fitted` is what trims it on a
/// short window rather than showing nothing.
fn qr_rows(payload: &str) -> Option<Vec<String>> {
    qr_rows_quiet(payload, true)
}

/// The same code without its quiet zone. A 25-row window has 21 rows
/// inside the card: the four-module margin costs two of them, and four
/// rows of margin is a luxury next to showing no code at all. The card's
/// light fill around the code is the quiet zone in that case.
fn qr_rows_quiet(payload: &str, quiet: bool) -> Option<Vec<String>> {
    if payload.is_empty() {
        return None;
    }
    let code =
        qrcode::QrCode::with_error_correction_level(payload.as_bytes(), qrcode::EcLevel::L).ok()?;
    let qr = code
        .render::<qrcode::render::unicode::Dense1x2>()
        .quiet_zone(quiet)
        .dark_color(qrcode::render::unicode::Dense1x2::Dark)
        .light_color(qrcode::render::unicode::Dense1x2::Light)
        .build();
    Some(qr.lines().map(str::to_string).collect())
}

/// The code sized for `height` rows: the full one when it fits, else the
/// one without the quiet zone. It returns the trimmed code even when that
/// is still too tall, so the caller can say how many rows are missing.
fn qr_rows_fitted(payload: &str, height: u16) -> Option<Vec<String>> {
    let full = qr_rows(payload)?;
    if full.len() <= height as usize {
        return Some(full);
    }
    qr_rows_quiet(payload, false)
}

/// The columns those rows need, quiet zone included.
fn qr_width(rows: &[String]) -> u16 {
    rows.iter().map(|l| l.chars().count()).max().unwrap_or(0) as u16
}

/// Every pane is one rounded card: outline, title in the top border, and
/// the card fill painted underneath the content. Returns the inner rect.
fn card(f: &mut Frame, area: Rect, title: &str) -> Rect {
    card_pad(f, area, title, 2)
}

/// The same card with the version tucked into the top-right corner of the
/// border, opposite the title on the launch screen.
fn card_with_version(f: &mut Frame, area: Rect, title: &str, version: &str) -> Rect {
    card_pad_with_right(f, area, title, Some(version), 2, theme::border())
}

/// The same card with a border that is not the resting colour — the hero
/// uses it while a payment is flashing.
fn card_border(f: &mut Frame, area: Rect, title: &str, border: Style) -> Rect {
    card_pad_border(f, area, title, 2, border)
}

/// `pad` columns of breathing room on each side. The QR card uses none:
/// one column of padding is enough to push a code out of its own box.
fn card_pad(f: &mut Frame, area: Rect, title: &str, pad: u16) -> Rect {
    card_pad_border(f, area, title, pad, theme::border())
}

fn card_pad_border(f: &mut Frame, area: Rect, title: &str, pad: u16, border: Style) -> Rect {
    card_pad_with_right(f, area, title, None, pad, border)
}

fn card_pad_with_right(
    f: &mut Frame,
    area: Rect,
    title: &str,
    right_title: Option<&str>,
    pad: u16,
    border: Style,
) -> Rect {
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border)
        .style(theme::card())
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(title.to_string(), theme::accent_bold()),
            Span::raw(" "),
        ]))
        .padding(Padding::horizontal(pad));
    if let Some(right) = right_title {
        block = block.title_top(
            Line::from(vec![
                Span::raw(" "),
                Span::styled(right.to_string(), theme::muted()),
                Span::raw(" "),
            ])
            .right_aligned(),
        );
    }
    let inner = block.inner(area);
    f.render_widget(block, area);
    inner
}

fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) = (a, b) else {
        return a;
    };
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color::Rgb(f(ar, br), f(ag, bg), f(ab, bb))
}

/// The hero number: orange at the left, warm cream at the right, then the
/// ticker. Spans so the gradient survives line wrapping and centering.
fn balance_spans(amount: &str) -> Vec<Span<'static>> {
    let chars: Vec<char> = amount.chars().collect();
    let n = chars.len().max(1) as f32;
    let (from, to) = {
        let p = theme::palette();
        (p.accent, p.accent_soft)
    };
    let mut spans: Vec<Span<'static>> = chars
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let color = lerp_color(from, to, i as f32 / n);
            Span::styled(
                c.to_string(),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            )
        })
        .collect();
    spans.push(Span::styled(
        " XMR",
        Style::default().fg(to).add_modifier(Modifier::BOLD),
    ));
    spans
}

/// Builds a pane's lines while tracking where the focused field is:
/// ratatui can draw a Paragraph but can't report where it put anything,
/// so the cursor position is computed as the rows are laid out.
struct Form {
    lines: Vec<Line<'static>>,
    x: u16,
    y: u16,
    w: u16,
    focus: Option<Focus>,
    cursor: Option<Position>,
}

impl Form {
    fn new(area: Rect) -> Self {
        Self {
            lines: Vec::new(),
            x: area.x,
            y: area.y,
            w: area.width,
            focus: None,
            cursor: None,
        }
    }

    fn set_focus(&mut self, f: Option<Focus>) {
        self.focus = f;
    }

    fn rows(&mut self, spans: Vec<Span<'static>>) {
        self.lines.push(Line::from(spans));
        self.y = self.y.saturating_add(1);
    }

    fn blank(&mut self) {
        self.rows(vec![]);
    }

    /// Content rows indent past the focus-bar column, so a pane's
    /// headings, key/value rows and fields all share one left edge.
    fn lead(&self) -> Vec<Span<'static>> {
        vec![
            Span::raw(" ".repeat(theme::GUTTER as usize)),
            Span::raw("  "),
        ]
    }

    fn label(&self, k: &str) -> Span<'static> {
        Span::styled(
            format!("{k:<w$} ", w = theme::LABEL_W as usize),
            theme::muted(),
        )
    }

    fn raw(&mut self, text: &str, style: Style) {
        let mut spans = self.lead();
        spans.push(Span::styled(text.to_string(), style));
        self.rows(spans);
    }

    /// A continuation row of a key/value pair, aligned to the value
    /// column so wrapped values read as one field.
    fn value(&mut self, text: &str, style: Style) {
        let mut spans = vec![Span::raw(" ".repeat(VALUE_X as usize))];
        spans.push(Span::styled(text.to_string(), style));
        self.rows(spans);
    }

    fn dim(&mut self, text: &str) {
        self.raw(text, theme::muted());
    }

    /// A paragraph too long for one row, wrapped on words at the pane's
    /// width. The continuation rows keep the content indent, so a wrapped
    /// note still reads as one block rather than spilling to the border.
    fn wrap(&mut self, text: &str, style: Style) {
        let indent = theme::GUTTER as usize + 2;
        let width = (self.w as usize).saturating_sub(indent).max(1);
        let mut line = String::new();
        for word in text.split_whitespace() {
            let fits = line.chars().count() + 1 + word.chars().count() <= width;
            if !line.is_empty() && !fits {
                self.wrapped_row(&line, indent, style);
                line.clear();
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        if !line.is_empty() {
            self.wrapped_row(&line, indent, style);
        }
    }

    fn wrapped_row(&mut self, text: &str, indent: usize, style: Style) {
        let mut spans = vec![Span::raw(" ".repeat(indent))];
        spans.push(Span::styled(text.to_string(), style));
        self.rows(spans);
    }

    fn heading(&mut self, text: &str) {
        let mut spans = self.lead();
        spans.push(Span::styled(text.to_string(), theme::accent_bold()));
        self.rows(spans);
    }

    fn heading_count(&mut self, text: &str, n: usize) {
        let mut spans = self.lead();
        spans.push(Span::styled(text.to_string(), theme::accent_bold()));
        spans.push(Span::styled(format!(" · {n}"), theme::muted()));
        self.rows(spans);
    }

    fn hint(&mut self, text: &str) {
        self.raw(text, theme::muted());
    }

    /// A row of key hints: the keys take the accent, what they do stays
    /// muted, so the eye finds the keys without reading the sentence.
    fn keys(&mut self, pairs: &[(&str, &str)]) {
        let mut spans = self.lead();
        for (i, (k, d)) in pairs.iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled("  ·  ", theme::rule()));
            }
            spans.push(Span::styled((*k).to_string(), theme::accent_bold()));
            spans.push(Span::raw(" "));
            spans.push(Span::styled((*d).to_string(), theme::muted()));
        }
        self.rows(spans);
    }

    fn note(&mut self, sev: Severity, text: &str) {
        let mut spans = self.lead();
        spans.push(Span::styled(sev.glyph().to_string(), sev.style()));
        spans.push(Span::styled(format!(" {text}"), sev.style()));
        self.rows(spans);
    }

    /// Key/value row, optionally with a right-aligned annotation (the
    /// `[c] copy` affordances). Read-only, so an over-long value is
    /// clipped rather than scrolled.
    fn kv_end(&mut self, k: &str, v: &str, vstyle: Style, end: Option<(String, Style)>) {
        // 3, not 2: one space of air between the value and the annotation.
        let end_w = end.as_ref().map_or(0, |(t, _)| t.chars().count() + 3);
        let field_w = (self.w as usize)
            .saturating_sub(VALUE_X as usize)
            .saturating_sub(end_w)
            .max(4);
        let mut spans = self.lead();
        spans.push(self.label(k));
        spans.push(Span::styled(theme::clip(v, field_w), vstyle));
        if let Some((txt, st)) = end {
            let pad = (self.w as usize)
                .saturating_sub(VALUE_X as usize + field_w + txt.chars().count() + 1);
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(txt, st));
        }
        self.rows(spans);
    }

    fn kv(&mut self, k: &str, v: &str, vstyle: Style) {
        self.kv_end(k, v, vstyle, None);
    }

    fn help_row(&mut self, k1: &str, d1: &str, k2: &str, d2: &str) {
        let mut spans = self.lead();
        spans.push(Span::styled(format!("{k1:<10}"), theme::accent_bold()));
        spans.push(Span::styled(format!("{d1:<26}"), theme::text()));
        spans.push(Span::styled(format!("{k2:<10}"), theme::accent_bold()));
        spans.push(Span::styled(d2.to_string(), theme::text()));
        self.rows(spans);
    }

    fn hairline(&mut self) {
        let mut spans = self.lead();
        spans.push(Span::styled(
            theme::HAIRLINE
                .to_string()
                .repeat(self.w.saturating_sub(VALUE_X) as usize),
            theme::rule(),
        ));
        self.rows(spans);
    }

    /// The tail of `value` that fits in `field_w` columns, plus how many
    /// characters scrolled off the front. A Monero address is 95
    /// characters, so an editable field has to scroll to keep both the
    /// cursor and the validation annotation on screen.
    fn tail(value: &str, field_w: usize) -> (String, usize) {
        let chars: Vec<char> = value.chars().collect();
        if chars.len() <= field_w {
            return (chars.into_iter().collect(), 0);
        }
        let skip = chars.len() - field_w;
        (chars[skip..].iter().collect::<String>(), skip)
    }

    fn field_end(
        &mut self,
        label: &str,
        f: Focus,
        value: &str,
        secret: bool,
        end: Option<(String, Style)>,
    ) {
        self.field_end_tint(label, f, value, secret, theme::text(), end);
    }

    /// `field_end`, with the value in a chosen style: an address the app
    /// will use on its own is dim, while one typed here is real input.
    fn field_end_tint(
        &mut self,
        label: &str,
        f: Focus,
        value: &str,
        secret: bool,
        vstyle: Style,
        end: Option<(String, Style)>,
    ) {
        let focused = self.focus == Some(f);
        // 3, not 2: one space of air between the value and the annotation.
        let end_w = end.as_ref().map_or(0, |(t, _)| t.chars().count() + 3);
        let field_w = (self.w as usize)
            .saturating_sub(VALUE_X as usize)
            .saturating_sub(end_w)
            .max(4);
        let (raw, _skip) = Self::tail(value, field_w);
        let shown = if secret {
            "*".repeat(raw.chars().count())
        } else {
            raw
        };
        let shown_len = shown.chars().count();
        let mut spans = vec![
            Span::raw(" ".repeat(theme::GUTTER as usize)),
            Span::styled(
                if focused { theme::BAR } else { " " }.to_string(),
                theme::accent(),
            ),
            Span::raw(" "),
        ];
        spans.push(self.label(label));
        spans.push(Span::styled(shown, vstyle));
        if focused {
            let max_x = self.x.saturating_add(self.w.saturating_sub(1));
            let cursor_x = self
                .x
                .saturating_add(VALUE_X)
                .saturating_add(shown_len as u16)
                .min(max_x);
            self.cursor = Some(Position::new(cursor_x, self.y));
        }
        if let Some((txt, st)) = end {
            let pad = (self.w as usize)
                .saturating_sub(VALUE_X as usize + field_w + txt.chars().count() + 1);
            spans.push(Span::raw(" ".repeat(pad)));
            spans.push(Span::styled(txt, st));
        }
        // A focused field is a filled input, not just a caret: the whole
        // row gets the surface fill so the eye lands on the editable line.
        if focused {
            for s in &mut spans {
                s.style = s.style.bg(theme::palette().surface);
            }
            let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
            if used < self.w as usize {
                spans.push(Span::styled(
                    " ".repeat(self.w as usize - used),
                    theme::field(),
                ));
            }
        }
        self.rows(spans);
    }

    fn field(&mut self, label: &str, f: Focus, value: &str, secret: bool) {
        self.field_end(label, f, value, secret, None);
    }

    /// Two editable fields on one row — `sell BTC → buy XMR` — so a pair
    /// is a single ticket line instead of two stacked ones. Both cells are
    /// short (a ticker), so neither needs the full value column.
    fn field_pair(&mut self, a: (&str, Focus, &str), arrow: &str, b: (&str, Focus, &str)) {
        let (l1, f1, v1) = a;
        let (l2, f2, v2) = b;
        const CELL: usize = 6;
        let mut spans = vec![
            Span::raw(" ".repeat(theme::GUTTER as usize)),
            Span::styled(
                if self.focus == Some(f1) || self.focus == Some(f2) {
                    theme::BAR
                } else {
                    " "
                }
                .to_string(),
                theme::accent(),
            ),
            Span::raw(" "),
        ];
        let mut used = theme::GUTTER as usize + 2;
        let mut cursor = None;
        for (i, (label, f, v)) in [(l1, f1, v1), (l2, f2, v2)].into_iter().enumerate() {
            if i == 1 {
                spans.push(Span::styled(arrow.to_string(), theme::rule()));
                used += arrow.chars().count();
            }
            let lab = format!("{label:<5} ");
            spans.push(Span::styled(lab.clone(), theme::muted()));
            used += lab.chars().count();
            // A ticker is shown upper case even while it is typed: the
            // field, the chain row and the lists all spell a coin the
            // same way.
            let (shown, skip) = Self::tail(&v.to_uppercase(), CELL);
            let n = shown.chars().count();
            let on = self.focus == Some(f);
            let st = if on {
                theme::text().bg(theme::palette().surface)
            } else {
                theme::text()
            };
            spans.push(Span::styled(shown, st));
            if on {
                let at = (skip + n).min(CELL);
                cursor = Some(Position::new(self.x + (used + at) as u16, self.y));
            }
            used += n;
            if n < CELL {
                let pad = CELL - n;
                spans.push(Span::styled(
                    " ".repeat(pad),
                    if on { theme::field() } else { theme::text() },
                ));
                used += pad;
            }
        }
        if used < self.w as usize {
            spans.push(Span::raw(" ".repeat(self.w as usize - used)));
        }
        self.cursor = self.cursor.or(cursor);
        self.rows(spans);
    }

    /// A value that spills over several rows (a pasted 25-word seed).
    /// Wrapped here rather than by `Paragraph::wrap` so the cursor can
    /// land on the field's *last* row.
    fn field_wrapped(&mut self, label: &str, f: Focus, value: &str) {
        let avail = self.w.saturating_sub(VALUE_X).max(8) as usize;
        if value.chars().count() <= avail {
            self.field(label, f, value, false);
            return;
        }
        let chunks = theme::wrap_words(value, avail);
        let focused = self.focus == Some(f);
        let last = chunks.len().saturating_sub(1);
        for (i, chunk) in chunks.iter().enumerate() {
            let mut spans = vec![
                Span::raw(" ".repeat(theme::GUTTER as usize)),
                Span::styled(
                    if focused && i == 0 { theme::BAR } else { " " }.to_string(),
                    theme::accent(),
                ),
                Span::raw(" "),
            ];
            if i == 0 {
                spans.push(self.label(label));
            } else {
                spans.push(Span::raw(" ".repeat(theme::LABEL_W as usize + 1)));
            }
            spans.push(Span::styled(chunk.clone(), theme::text()));
            if focused && i == last {
                self.cursor = Some(Position::new(
                    self.x + VALUE_X + chunk.chars().count() as u16,
                    self.y,
                ));
            }
            self.rows(spans);
        }
    }

    /// Rows filled so far, so a card can be sized to what it holds.
    fn height(&self) -> u16 {
        self.lines.len() as u16
    }

    /// Move a form built at a placeholder origin onto the card, taking
    /// the cursor with it.
    fn translate(&mut self, x: u16, y: u16) {
        // Where the form started, not where it ended: `rows` walks `y`
        // down as it builds them, so by now `self.y` sits one past the
        // last row. Subtracting that put the caret at the card's top
        // edge — typing a password moved it onto the network line.
        let top = self.y.saturating_sub(self.lines.len() as u16);
        if let Some(c) = self.cursor.as_mut() {
            c.x = c.x.saturating_sub(self.x).saturating_add(x);
            c.y = c.y.saturating_sub(top).saturating_add(y);
        }
        self.x = x;
        self.y = y;
    }

    fn finish(self) -> (Vec<Line<'static>>, Option<Position>) {
        (self.lines, self.cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The card pads keys to 10 columns and first descriptions to 26; a
    /// longer string pushes the next column sideways instead of wrapping,
    /// which is how `/create · /restore` once ate its own row.
    #[test]
    fn help_rows_fit_their_columns() {
        for (k1, d1, k2, _) in HELP.iter().chain(HELP_LOCK) {
            assert!(k1.chars().count() <= 10, "key too wide: {k1}");
            assert!(d1.chars().count() <= 26, "description too wide: {d1}");
            assert!(k2.chars().count() <= 10, "key too wide: {k2}");
        }
    }

    /// The send tick obeys the same switch as the arrival cue: `/set sound
    /// off` means neither plays.
    #[test]
    fn the_send_tick_follows_the_sound_setting() {
        let mut app = App::new();
        app.sound = true;
        app.on_sent();
        assert!(app.send_chime);
        let mut app = App::new();
        app.sound = false;
        app.on_sent();
        assert!(!app.send_chime);
    }

    #[test]
    fn eta_text_switches_units() {
        assert_eq!(eta_text(Duration::from_secs(0)), "0s");
        assert_eq!(eta_text(Duration::from_secs(45)), "45s");
        assert_eq!(eta_text(Duration::from_secs(240)), "4m");
        assert_eq!(eta_text(Duration::from_secs(260)), "4m 20s");
        assert_eq!(eta_text(Duration::from_secs(3_600)), "1h");
        assert_eq!(eta_text(Duration::from_secs(4_320)), "1h 12m");
        assert_eq!(eta_text(Duration::from_secs(90_000)), "1d 1h");
    }

    /// The picker is a preview: walking it recolours the app, esc puts
    /// back what was running, and only Enter keeps a palette.
    #[test]
    fn theme_picker_previews_live_and_only_enter_keeps() {
        let _guard = theme::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        theme::set("ember");
        let mut app = App::new();
        app.open_theme_picker();
        assert_eq!(app.theme_picker.unwrap().sel, theme::current());
        // A lap of the list comes back to the palette it started on.
        for _ in 0..theme::count() {
            app.theme_picker_move(1);
            assert_eq!(theme::current(), app.theme_picker.unwrap().sel);
        }
        assert_eq!(theme::palette().name, "ember");
        // Up from the first row wraps to the last one.
        app.theme_picker_move(-1);
        assert_eq!(theme::current(), theme::count() - 1);
        // Walking past a theme must not save it; esc is the undo.
        app.cancel_theme_picker();
        assert!(app.theme_picker.is_none());
        assert_eq!(theme::palette().name, "ember");

        app.open_theme_picker();
        app.theme_picker_move(3);
        let shown = theme::palette().name;
        assert_eq!(app.take_theme_picker(), Some(shown));
        assert_eq!(theme::palette().name, shown);
        theme::set("ember");
    }

    #[test]
    fn rate_keeps_a_decimal_while_it_is_slow() {
        assert_eq!(rate_text(120.4), "120 blk/s");
        assert_eq!(rate_text(10.0), "10 blk/s");
        assert_eq!(rate_text(1.53), "1.5 blk/s");
        assert_eq!(rate_text(0.4), "0.4 blk/s");
    }

    #[test]
    fn rate_needs_two_readings_and_resets_on_a_new_scan() {
        let mut r = ScanRate::default();
        let t0 = Instant::now();
        // The first reading has nothing to compare against.
        r.sample(t0, ScanPhase::Plain, 0);
        assert_eq!(r.per_sec, 0.0);
        // 100 blocks in two seconds is 50/s, and it is taken as-is:
        // damping the first measurement would understate a restore.
        r.sample(t0 + Duration::from_secs(2), ScanPhase::Plain, 100);
        assert!((r.per_sec - 50.0).abs() < 1e-6, "{}", r.per_sec);
        // A phase change is a different region at a different speed.
        r.sample(t0 + Duration::from_secs(4), ScanPhase::Backfill, 0);
        assert_eq!(r.per_sec, 0.0);
        r.sample(t0 + Duration::from_secs(6), ScanPhase::Backfill, 80);
        assert!(r.per_sec > 0.0);
        // A cursor that went backwards is a new scan, not a stall.
        r.sample(t0 + Duration::from_secs(8), ScanPhase::Backfill, 10);
        assert_eq!(r.per_sec, 0.0);
    }

    /// A node that stops answering must not leave a two-day estimate on
    /// screen forever: with no movement the average decays on its own.
    #[test]
    fn a_stall_pulls_the_rate_down() {
        let mut r = ScanRate::default();
        let t0 = Instant::now();
        r.sample(t0, ScanPhase::Backfill, 0);
        r.sample(t0 + Duration::from_secs(2), ScanPhase::Backfill, 100);
        let fast = r.per_sec;
        for s in 1..=20 {
            r.sample(t0 + Duration::from_secs(2 + s), ScanPhase::Backfill, 100);
        }
        assert!(r.per_sec < fast * 0.5, "{} vs {fast}", r.per_sec);
    }

    fn row(hash: &str, height: u64, amount: u64, label: &str, note: Option<&str>) -> HistoryRow {
        HistoryRow {
            kind: '+',
            height,
            amount,
            tx_hash: hash.to_string(),
            label: label.to_string(),
            subaddress: None,
            sub_name: None,
            time: 0,
            fee: None,
            raw: None,
            tx_key: None,
            note: note.map(str::to_string),
            fiat: None,
            fiat_value: None,
        }
    }

    /// `/find` matches what the row shows and what the person wrote, and
    /// nothing else — a filter that matches everything is not a filter.
    #[test]
    fn a_filter_matches_the_columns_and_the_note() {
        let r = row(
            "a1b2c3d4",
            2_845_098,
            2_500_000_000_000,
            "received",
            Some("rent march"),
        );
        assert!(history_matches(&r, "a1b2"), "hash prefix");
        assert!(history_matches(&r, "RECEIVED"), "case folds");
        assert!(history_matches(&r, "rent"), "note");
        assert!(history_matches(&r, "2845098"), "height");
        assert!(history_matches(&r, "main"), "address column");
        assert!(history_matches(&r, "2.5"), "amount as shown");
        assert!(!history_matches(&r, "salary"), "not present");
        assert!(history_matches(&r, "  "), "blank matches everything");
    }

    /// The address column shows the name and the index, and `/find` looks
    /// through both: searching "rent" must find the payment even though
    /// the chain knows nothing about the word.
    #[test]
    fn a_named_row_shows_and_searchs_by_its_name() {
        let mut r = row("a1b2", 10, 1_000, "received", None);
        r.subaddress = Some((0, 3));
        assert_eq!(r.sub_label(), "sub 3", "unlabelled, as before");
        r.sub_name = Some("rent".to_string());
        assert_eq!(r.sub_label(), "sub 3 rent");
        assert!(history_matches(&r, "rent"), "name searchable");
        assert!(history_matches(&r, "sub 3"), "index still there");
    }

    /// Filtering keeps the selected transaction selected while it
    /// survives; when the filter hides it the list starts over and the
    /// detail view closes — never a detail for an invisible row.
    #[test]
    fn a_filter_keeps_the_selection_on_its_own_transaction() {
        let rows = vec![
            row("aa11", 10, 1_000_000_000_000, "received", Some("rent")),
            row("bb22", 11, 2_000_000_000_000, "spent", None),
            row("cc33", 12, 3_000_000_000_000, "received", None),
            row("dd44", 13, 4_000_000_000_000, "spent", None),
        ];
        let mut app = App::new();
        app.hist_sel = 2; // cc33
        app.set_history(rows.clone());
        assert_eq!(
            app.view.history_total, 4,
            "the wallet's count, not the view's"
        );
        assert_eq!(app.hist_sel, 2, "no filter leaves the selection alone");

        // cc33 survives "received" but moves from index 2 to 1: the
        // selection follows the transaction, not the row number.
        app.hist_filter = Some("received".to_string());
        app.show_tx = true;
        app.set_history(rows.clone());
        assert_eq!(app.view.history.len(), 2);
        assert_eq!(app.hist_sel, 1, "the same transaction at its new index");
        assert!(app.show_tx, "still visible, so the detail stays");

        // A selection the filter hides clears to the top and closes.
        app.hist_filter = Some("rent".to_string());
        app.set_history(rows.clone());
        assert_eq!(app.view.history.len(), 1);
        assert_eq!(app.view.history[0].tx_hash, "aa11");
        assert_eq!(app.hist_sel, 0);
        assert!(!app.show_tx);

        // Nothing matches: an empty view, still safe to draw.
        app.hist_filter = Some("no such payment".to_string());
        app.set_history(rows.clone());
        assert!(app.view.history.is_empty());
        assert_eq!(app.hist_sel, 0);

        // Clearing puts every row back.
        app.hist_filter = None;
        app.set_history(rows);
        assert_eq!(app.view.history.len(), 4);
        assert_eq!(app.view.history_total, 4);
    }

    /// Both ends of the address, and a short string has no fingerprint to
    /// offer — a verification line for something unverified is worse than
    /// none.
    #[test]
    fn a_fingerprint_is_both_ends_of_the_address() {
        let addr = "4AdUndXhGGM6kV3m4nNv7pQf2sT8wL6xB9cD1eF5gH7jK3mN8pQ2rS4tU6vW9xY";
        assert_eq!(
            address_fingerprint(addr).expect("fingerprint"),
            "4AdUndXh…tU6vW9xY",
            "first and last eight characters, nothing in between"
        );
        assert_eq!(address_fingerprint("4AdUnd"), None, "too short to verify");
        assert_eq!(address_fingerprint(""), None);
    }

    /// A link goes to the explorer for the chain the wallet is on, and
    /// testnet gets none rather than a URL that cannot answer.
    #[test]
    fn an_explorer_link_follows_the_network() {
        let hash = "a1b2";
        assert_eq!(
            explorer_url(0, hash).as_deref(),
            Some("https://xmrchain.net/tx/a1b2")
        );
        assert_eq!(
            explorer_url(1, hash).as_deref(),
            Some("https://stagenet.xmrchain.net/tx/a1b2")
        );
        assert_eq!(explorer_url(2, hash), None, "no testnet guess");
    }

    /// The asset list is the pair picker: what is typed filters ticker,
    /// name and chain, and Enter takes the whole row — ticker *and*
    /// chain, because `usdt` alone is not an asset.
    #[test]
    fn the_asset_list_takes_the_ticker_and_its_chain() {
        let mut app = App::new();
        app.unlocked = true;
        app.pane = Pane::Swap;
        app.swap.rate = Some(swap::Rate::default());

        app.open_asset_picker(SwapSide::Sell);
        assert!(app.asset_picker.is_some());
        assert_eq!(app.focus, None, "the list owns the keyboard");
        for c in "tron".chars() {
            app.asset_picker_type(c);
        }
        let rows = app.asset_rows();
        assert!(rows.iter().all(|a| a.matches("tron")), "{rows:?}");
        assert!(
            rows.iter()
                .any(|a| a.ticker == "usdt" && a.network == "tron"),
            "the chain finds the ticker: {rows:?}"
        );

        let sel = app
            .asset_rows()
            .iter()
            .position(|a| a.ticker == "usdt" && a.network == "tron")
            .expect("a usdt row on tron");
        app.asset_picker_goto(sel);
        let (side, asset) = app.take_asset_picker().expect("a pick");
        assert_eq!(side, SwapSide::Sell);
        assert_eq!(asset.network, "tron");
        assert_eq!(app.swap.from, "usdt");
        assert_eq!(app.swap.from_net, "tron");
        assert!(app.swap.rate.is_none(), "the old quote priced another pair");
        assert_eq!(app.focus, None);
    }

    /// ↑↓ on a sell or buy field walks the chains that ticker is offered
    /// on; a single-chain ticker has nothing to walk and keeps still.
    #[test]
    fn the_arrows_walk_the_chains_of_a_multi_chain_ticker() {
        let mut app = App::new();
        app.unlocked = true;
        app.pane = Pane::Swap;
        app.swap.from = "usdt".to_string();
        app.focus = Some(Focus::SwFrom);

        let before = app.swap.net_of(true, &app.swap_assets);
        app.nav(1);
        let after = app.swap.net_of(true, &app.swap_assets);
        assert_ne!(before, after, "usdt is on more than one chain");
        assert_ne!(after, "usdt", "a chain id, not the ticker");

        // One chain: the arrows leave the field alone.
        app.swap.from = "xmr".to_string();
        app.swap.from_net.clear();
        app.nav(1);
        assert_eq!(app.swap.net_of(true, &app.swap_assets), "xmr");
        assert!(app.swap.from_net.is_empty());
    }

    /// Receive-to is a list, and it ends in the row that hands out a new
    /// subaddress — the action that used to be a chord nobody knew.
    #[test]
    fn the_receive_to_list_ends_in_a_new_subaddress() {
        let mut app = App::new();
        app.unlocked = true;
        app.pane = Pane::Swap;
        app.swap.to = "xmr".to_string();
        app.view.known = 2;
        app.view.labels.insert((0, 1), "rent".to_string());

        let rows = app.payout_rows();
        assert_eq!(rows.len(), 4, "main, 0/1, 0/2, new: {rows:?}");
        assert_eq!(rows[0].1, PayoutChoice::Address(None));
        assert!(rows[1].0.contains("rent"), "the name is what is shown");
        assert_eq!(rows[3].1, PayoutChoice::New);

        app.receive_index = Some(0);
        app.open_payout_picker();
        app.payout_picker_move(-1);
        assert_eq!(app.take_payout_picker(), Some(PayoutChoice::New));
        assert!(app.payout_picker.is_none());
    }

    /// The payout field borrows the receive pane's selection: ↑↓ on it
    /// walks main and the subaddresses, and choosing one replaces an
    /// address typed by hand. Off XMR the arrows stay on the quote list,
    /// because this wallet can only supply an XMR address.
    #[test]
    fn swap_payout_arrows_walk_the_wallets_addresses() {
        let mut app = App::new();
        app.unlocked = true;
        app.pane = Pane::Swap;
        app.swap.to = "xmr".to_string();
        app.view.known = 2;
        app.receive_index = Some(0);
        app.focus = Some(Focus::SwPayout);

        app.nav(1);
        assert_eq!(app.receive_index, Some(1), "main then sub 1");
        app.swap.payout_addr = "typed elsewhere".to_string();
        app.nav(1);
        assert_eq!(app.receive_index, Some(2));
        assert!(
            app.swap.payout_addr.is_empty(),
            "picking one of ours replaces the typed address"
        );

        app.nav(1);
        assert_eq!(app.receive_index, Some(2), "clamped to the last address");
        app.swap.to = "btc".to_string();
        app.nav(1);
        assert_eq!(app.receive_index, Some(2), "no own address for btc");
    }

    /// `^A` swaps what the `receive to` field shows: the name kept here
    /// or the raw address. It is a display toggle, so neither the payout
    /// buffer nor the selected address moves.
    #[test]
    fn the_payout_field_toggles_between_name_and_address() {
        let mut app = App::new();
        app.unlocked = true;
        app.swap.to = "xmr".to_string();
        app.view.known = 1;
        app.view.labels.insert((0, 1), "rent".to_string());
        app.receive_index = Some(1);
        assert_eq!(app.receive_label(), "sub 1 rent");

        assert!(!app.swap.show_payout_addr, "the name is what is shown");
        let msg = app.toggle_payout_addr();
        assert!(app.swap.show_payout_addr);
        assert!(msg.contains("address"), "{msg}");

        let msg = app.toggle_payout_addr();
        assert!(!app.swap.show_payout_addr);
        assert!(msg.contains("sub 1 rent"), "{msg}");
        assert_eq!(app.receive_index, Some(1));
        assert!(app.swap.payout_addr.is_empty());
    }
}
