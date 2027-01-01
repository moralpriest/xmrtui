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

#[path = "app/drop.rs"]
mod app_drop;
#[path = "app/app_forms.rs"]
mod app_forms;
#[path = "app/app_navigation.rs"]
mod app_navigation;
#[path = "app/app_pickers.rs"]
mod app_pickers;
#[path = "app/app_state.rs"]
mod app_state;
mod format;
mod helpers;
mod pickers;
#[path = "render/render_cards.rs"]
mod render_cards;
#[path = "render/render_chrome.rs"]
mod render_chrome;
#[path = "render/render_local.rs"]
mod render_local;
#[path = "render/render_node.rs"]
mod render_node;
#[path = "render/render_outputs.rs"]
mod render_outputs;
#[path = "render/render_swap.rs"]
mod render_swap;
#[path = "render/render_system.rs"]
mod render_system;
#[path = "render/render_transactions.rs"]
mod render_transactions;
#[path = "render/render_welcome.rs"]
mod render_welcome;
mod support;
pub(super) use app_drop::OverlayKind;
pub(super) use format::*;
pub(super) use helpers::*;
use support::*;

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

/// Two key/description pairs per row — a help table reads faster than a
/// single long list.
pub(super) const HELP: &[(&str, &str, &str, &str)] = &[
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

pub(super) const HELP_LOCK: &[(&str, &str, &str, &str)] = &[
    ("c", "create a wallet", "r", "rename — needs password"),
    ("d", "delete — needs password", "/open", "a name not listed"),
    ("/restore", "recover from seed", "/node", "pick a daemon"),
    ("↑↓", "pick a wallet", "enter", "unlock it"),
    ("tab", "next field", "esc", "back"),
    ("q / ⌃c", "quit", "/", "commands and panes"),
];

#[cfg(test)]
mod tests;
