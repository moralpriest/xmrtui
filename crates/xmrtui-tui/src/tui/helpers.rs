use super::*;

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

pub(super) const STATUS_SECS: u64 = 6;

/// How an incoming payment announces itself: 1.6s of blinking, then a
/// steady line, gone after six. Long enough to catch from another window,
/// short enough that a wallet left open is not a light show.
pub(super) const PAID_BLINK: Duration = Duration::from_millis(160);
pub(super) const PAID_BLINK_UNTIL: Duration = Duration::from_millis(1600);
pub(super) const PAID_SHOW: Duration = Duration::from_millis(6000);
pub(super) const MENU_MAX: usize = 8;
/// Seconds of averaging for the scan-speed estimate: long enough to ride
/// out one slow batch, short enough that a real slowdown shows up.
pub(super) const RATE_TAU: f64 = 12.0;
/// Below this the estimate is noise, and an ETA from noise is worse than
/// no ETA: "1.2 blk/s" over a chain reads as days and is never right.
pub(super) const RATE_FLOOR: f64 = 0.05;
/// Braille spinner frame time. The 100ms draw loop advances it free.
pub(super) const SPIN_MS: u128 = 110;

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
pub(super) const TIP_FRESH: Duration = Duration::from_secs(120);
/// Rows a page-up/down moves a selection.
pub(super) const PAGE: i32 = 8;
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
pub(super) const VALUE_X: u16 = theme::GUTTER + 2 + theme::LABEL_W + 1;

/// What stealth mode prints in place of a number or an address. Bullets
/// on purpose: a mask that kept the digits' width — or worse, their
/// digits — would leak how much is there, which is the one thing being
/// hidden.
pub const HIDDEN: &str = "••••";

/// Official circled-M, block-art fallback when no graphics protocol
/// (ssh, tmux without passthrough, tiny terminals).
pub(super) const ASCII_LOGO: &[&str] = &[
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

    pub(super) fn next(self) -> Self {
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

pub(super) fn history_contains_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let (h, n) = (haystack.as_bytes(), needle.as_bytes());
        return h.len() >= n.len() && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

pub(super) fn history_u64_dec(mut v: u64, buf: &mut [u8; 20]) -> &str {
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

pub(super) fn history_xmr_short(pico: u64, buf: &mut [u8; 40]) -> &str {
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
pub(super) fn local_short(secs: u64) -> String {
    let (_, month, day, hour, minute) = local_parts(secs);
    format!("{month:02}-{day:02} {hour:02}:{minute:02}")
}

/// `2023-11-14 22:13 local`. Block times are UTC on chain; the screen
/// shows them on the same clock as the rest of the terminal.
pub(super) fn local_long(secs: u64) -> String {
    let (year, month, day, hour, minute) = local_parts(secs);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} local")
}

/// A date for a row that has none: an old file, not January 1970.
pub(super) fn history_date(time: u64) -> String {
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
pub(super) struct ScanRate {
    pub(super) phase: Option<ScanPhase>,
    pub(super) done: u64,
    pub(super) at: Instant,
    pub(super) per_sec: f64,
    /// A sample wide enough to mean something has landed. Before it, a
    /// rate of 0 is "not measured", not "stalled".
    pub(super) measured: bool,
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
    pub(super) fn sample(&mut self, now: Instant, phase: ScanPhase, done: u64) {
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
pub(super) const PASTE_MAX: usize = 8 * 1024;
