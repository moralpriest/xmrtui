mod bootstrap_cli;
mod cmd;
mod daemon;
mod i18n;
#[cfg(test)]
mod render_tests;
mod theme;
mod tui;

// The wallet, daemon transport, curated node list and swap client are
// UI-free and live in `xmrtui-core`, so the MCP server shares them
// rather than a second copy.
use xmrtui_core::{
    contacts, local, miner, node_auth, nodes, price, swap, tor, update, wallet, watch,
};

use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEventKind, KeyModifiers, MouseEvent,
    },
    execute,
    terminal::*,
};
use ratatui::prelude::*;
use std::{
    collections::HashMap,
    fmt::Write as _,
    io::{self, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::runtime::Runtime;
use zeroize::Zeroizing;

use monero_address::Network;
use monero_simple_request_rpc::SimpleRequestTransport;
use monero_wallet::address::MoneroAddress;
use theme::Severity;
use tui::{address_fingerprint, App, Click, HistoryRow, OutputRow, Pane, WalletFileAction};
use wallet::{
    apply_batch, build_and_send_from, change_password, default_file, draft_send_from, fetch_batch,
    next_batch, open_locked, save, Daemon, FeeLevel, FetchLanes, FetchedBatch, Keys, OpenWallet,
    ScanPhase, FETCH_LANES,
};

/// Blocks per batch in the TUI. One batch is one `get_blocks.bin` request
/// (`FETCH_CHUNK`), fetched without the wallet lock and applied in
/// `APPLY_CHUNK` slices under it. 250 is that request: large enough that
/// a round trip covers real ground, small enough to keep every lane busy.
const SCAN_BATCH: u64 = 250;

/// Blocks scanned per wallet-lock acquisition. Fetching stays batched at
/// `SCAN_BATCH`; only the CPU half is sliced so anything queued on the
/// wallet lock (a password change, the frame refresh, a quit save) waits
/// at most one slice instead of a whole batch.
const APPLY_CHUNK: usize = 16;

/// Wall-clock checkpoint interval for the wallet file. The block-count
/// save (every 2000) is not enough during a restore: a kill, a lost
/// terminal or a reboot would throw away up to an hour of scanning.
const SAVE_EVERY: Duration = Duration::from_secs(60);

/// How often the node's height is re-read on its own clock. Monero's
/// target block time is two minutes, so half a block keeps the tip on the
/// footer current without leaning hard on the node.
const TIP_POLL: Duration = Duration::from_secs(30);

/// One tip read gets this long. The transport has no timeout of its own,
/// and a read that never returns freezes the height every "synced" claim
/// is measured against.
const TIP_WAIT: Duration = Duration::from_secs(20);

/// How often the local node's own height is re-read for the Node pane.
/// Faster than `TIP_POLL` because the number only matters while it is
/// moving: a catching-up node adds blocks every second, not every minute.
const LOCAL_TIP_POLL: Duration = Duration::from_secs(5);

/// How often the Node pane's Tor line is refreshed. Tor steps its
/// bootstrap every few seconds, so a faster poll would only re-read the
/// same line.
const TOR_POLL: Duration = Duration::from_secs(2);

/// One clearnet node gets this long to answer the re-test. A dead node
/// takes the full timeout, and fourteen of those serially would make `r`
/// feel broken; the probes run concurrently, so the wait is this and not
/// this times the list. Onions get `ONION_PROBE_WAIT` instead.
const NODE_PROBE_WAIT: Duration = Duration::from_secs(8);

/// An onion gets longer than a clearnet node: the first dial after Tor
/// starts has to build a circuit, which has been measured at 16s cold.
/// Eight seconds would report a healthy node as `timed out`.
const ONION_PROBE_WAIT: Duration = Duration::from_secs(30);

/// A failing node gets this many curated replacements tried before the
/// app says no other node answered. Three dials rides out one operator's
/// outage without spending a minute on a dead list behind a live screen.
const FAILOVER_ATTEMPTS: usize = 3;

/// One failover dial gets this long for a clearnet node. Shorter than a
/// `/connect`: the person did not ask for this dial, so a silent node is
/// left behind rather than waited on. Onions get `ONION_PROBE_WAIT`.
const FAILOVER_WAIT: Duration = Duration::from_secs(5);

/// Immutable identity of the open wallet (`file`, `keys`, `network`),
/// kept outside the wallet mutex so read-only cards (`/seed`, `/keys`)
/// never wait behind an active scan batch. Cleared (and its keys zeroized)
/// whenever the wallet is locked or replaced.
#[derive(Clone)]
pub struct WalletIdentity {
    pub file: PathBuf,
    pub keys: wallet::Keys,
    pub network: Network,
}

/// Resolved OpenAlias result paired with the exact input alias and optional
/// batch row index that triggered the lookup, so a late DNS reply never
/// overwrites a recipient the user already edited.
pub struct ResolvedOpenAlias {
    pub alias: String,
    pub row: Option<usize>,
    pub address: String,
    pub msg: String,
}

/// Lock `shared`, recovering from a poisoned mutex rather than cascading a
/// panic from a background worker onto the TUI event loop.
fn lock_shared(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Shared {
    pub wallet: Option<Arc<tokio::sync::Mutex<OpenWallet>>>,
    pub wallet_identity: Option<WalletIdentity>,
    pub daemon: Option<Daemon>,
    pub daemon_url: String,
    /// The network `daemon_url` was dialled for. A stagenet host is not a
    /// candidate for a mainnet wallet: it would look connected while
    /// serving a different chain.
    pub daemon_net: String,
    pub daemon_status: daemon::ConnStatus,
    pub daemon_error: String,
    /// Stop signal for an active in-TUI `/bootstrap send` session.
    pub bootstrap_stop: Option<tokio::sync::oneshot::Sender<()>>,
    /// Live status line shown on `/local` during bootstrap send/receive.
    pub bootstrap_status: String,
    /// Active bootstrap ticket shown on `/local` while serving.
    pub bootstrap_ticket: Option<String>,
    /// Whether a node that stops answering mid-session is replaced by the
    /// next curated one. Session-only (`/set failover off`), never saved:
    /// which node the wallet talks to next is the user's call at unlock.
    pub failover: bool,
    pub network: Network,
    pub tip: u64,
    /// When `tip` was last read from a node. The height is a measurement,
    /// not a fact: the chain head moves every two minutes, so an unread
    /// tip is only good for as long as the poll behind it is alive.
    pub tip_seen: Option<Instant>,
    pub notice: String,
    /// Severity for the next notice, so the footer can colour errors
    /// instead of showing them as progress.
    pub notice_sev: Severity,
    pub gen: u64,
    /// Timing of the last scan batch, for `/debug`: the fetch/apply split
    /// is what separates a slow node from slow scanning. Empty until a
    /// batch has run.
    pub scan_stats: String,
    /// An incoming payment found while the wallet was already caught up,
    /// with what it is worth and when it landed. Taken by the UI on the
    /// next frame, which is where the flash and the bell belong: the
    /// scan task has no screen and must not know about one.
    pub paid: Option<(u64, Instant)>,
    /// A send was broadcast. Same contract as [`paid`](Self::paid): set by
    /// the worker that talked to the daemon, taken by the frame that turns
    /// it into the tick.
    pub sent: bool,
    pub swap_rate: Option<swap::Rate>,
    pub swap_trade: Option<swap::Trade>,
    pub swap_history: Vec<swap::SavedOrder>,
    /// Set by `swap_create` when a new trade is created so the event loop
    /// can open the send confirmation + password prompt for XMR-funded swaps
    /// without firing on saved orders loaded at startup.
    pub swap_just_created: bool,
    pub swap_msg: String,
    /// The catalogue of assets and chains, once it has been read. Taken
    /// by the UI on the next frame, like the rate.
    pub swap_assets: Option<Vec<swap::Asset>>,
    pub swap_sell_price: Option<(String, price::Price)>,
    pub swap_sell_price_fetching: Option<(String, String)>,
    /// Key and time of the last failed on-demand swap quote, so a failing
    /// price API is not asked again on every frame.
    pub swap_sell_price_failed: Option<(String, String, Instant)>,
    /// Resolved OpenAlias ready to fill `app.s_addr` (or batch row) if unchanged.
    pub resolved_openalias: Option<ResolvedOpenAlias>,
    pub send_fiat_price: Option<price::Price>,
    pub send_fiat_fetching: Option<String>,
    /// Currency and time of the last failed on-demand send/card quote.
    pub send_fiat_failed: Option<(String, Instant)>,
    /// A send whose fee has been quoted by the worker, with the built
    /// transaction that produced the quote. The UI takes both on the next
    /// refresh and turns them into the confirm screen, which is the only
    /// place a fee belongs — it is not a notice.
    pub send_draft: Option<(tui::SendConfirm, wallet::SendDraft)>,
    /// Why a send quote or broadcast failed, taken by the next frame and
    /// shown as a persistent note on the send form. The footer alone is
    /// six seconds and a scan notice can overwrite it before the person
    /// looks up from the form.
    pub send_error: Option<String>,
    /// The file that was open last. A lock drops the wallet, not the
    /// name: the unlock form reopens this one without making anyone
    /// remember which of their wallets they had up.
    pub pending_file: Option<PathBuf>,
    /// The fiat currency to quote, or `None` when turned off. `usd`
    /// unless a saved choice says otherwise.
    pub fiat: Option<String>,
    /// The currency to come back to when the quote is turned on again
    /// for this session, kept while `fiat` is `None`: `f` hides the quote
    /// without forgetting which one it was.
    pub fiat_last: Option<String>,
    /// The last quote, with the currency it is in and when it arrived.
    /// Kept through a failed poll so an outage dims to an age, not a gap.
    pub price: Option<price::Price>,
    /// Historical XMR/fiat points for the activity rows, cached per
    /// currency so switching `/fiat` back and forth does not refetch a
    /// range that is already in memory.
    pub hist_prices: HashMap<String, Arc<price::HistSeries>>,
    /// The last historical fetch started: `(currency, from, to, when)`.
    /// Stops the frame loop from starting a request every frame while
    /// one runs or after one failed.
    pub hist_fetch: Option<(String, u64, u64, Instant)>,
    /// Results of the Node pane's re-test, replaced as one round when all
    /// probes finish. A per-row stream would draw half a round as if it
    /// were the answer.
    pub node_health: Vec<tui::NodeHealth>,
    pub node_testing: bool,
    /// Whether the Tor proxy answers and how far its bootstrap has got.
    /// Measured by `spawn_tor_poll`, not by a draw.
    pub tor_state: tui::TorState,
    pub local: Option<local::LocalNode>,
    /// The height the local child's own RPC last reported. `None` while no
    /// child runs or none answers: the wallet's tip belongs to whichever
    /// node it is dialled to, which during catch-up is still a remote.
    pub local_tip: Option<u64>,
    /// Why the child's RPC did not give a height, as last measured. A node
    /// that runs but answers nothing is not "still starting" for ever: the
    /// pane has to be able to say what came back instead.
    pub local_error: Option<String>,
    /// Everything the child's own `get_info` reports. Read on its own clock,
    /// independent of the wallet, because a node keeps syncing while the
    /// wallet is locked or dialled somewhere else.
    pub local_info: Option<local::LocalInfo>,
    /// Blocks per second since the previous height measurement.
    pub local_rate: f64,
    /// The child's log tail, newest last: its bootstrapping steps, which no
    /// RPC answers until they are done.
    pub local_log: Vec<String>,
    /// A child is coming up; a second `/connect local` must wait for it
    /// rather than spawn one that fights for the same RPC port.
    pub local_starting: bool,
    /// Stop was pressed while that child was still starting: end it as soon
    /// as there is a process to end. Nothing else sets this, because nothing
    /// else may stop a node.
    pub local_cancel: bool,
    /// `/connect local` arrived while the child was starting: dial it as
    /// soon as the RPC answers instead of waiting to catch up.
    pub local_connect_now: bool,
    /// `x` on `/local` this session: the auto-start is not undone at the
    /// next unlock. Only a restart, `/set local on`, or an explicit start
    /// brings it back, so a stop means stopped.
    pub local_declined: bool,
    /// What systemd says about the local node's unit, refreshed by
    /// `spawn_local_service_poll` — never by the draw or the event loop.
    pub local_service: local::ServiceState,
    /// The network whose unit the pane is showing. `None` while `/local` is
    /// closed, which is what tells the poller it can skip the call.
    pub local_service_network: Option<String>,
    /// The network [`local_service`](Self::local_service) describes. Kept
    /// with the state so a unit for one network is never read as the other's
    /// after a switch.
    pub local_service_for: Option<String>,
    /// A detail poll is already reading that unit's RPC, so the service
    /// poller must not start a second one.
    pub local_service_detail: bool,
    /// Solo mining: the control the worker threads obey, and the run's
    /// published state for the pane. The loop that owns the threads
    /// keeps `miner_control` set for exactly the run's lifetime, so a
    /// stop from the event loop is just `stop()` on it.
    pub miner_control: Option<Arc<miner::Control>>,
    pub miner_running: bool,
    pub miner_pool: Option<String>,
    pub miner_threads: usize,
    pub miner_height: Option<u64>,
    pub miner_difficulty: u128,
    pub miner_reward: u64,
    pub miner_hashrate: f64,
    /// This template's hashes. Published per-template, reset on each fetch.
    pub miner_hashes: u64,
    /// Hashes across the whole run, never reset while the miner runs.
    pub miner_total_hashes: u64,
    pub miner_found: u64,
    /// Solutions the daemon refused: a stale template, a bad block, a
    /// node that will not take submissions. Counted apart from found.
    pub miner_rejected: u64,
    pub miner_templates: u64,
    /// Current phase for the pane: fetching / dataset / searching /
    /// submitting / stopped. Published by the loop, never guessed.
    pub miner_phase: String,
    /// Hex id of the last block this run submitted and the daemon took.
    pub miner_last_block: Option<String>,
    /// `(seed_height, seed_hash)` of the template under search.
    pub miner_seed_height: u64,
    pub miner_seed_hash: [u8; 32],
    /// Where the daemon left the reserve space in the coinbase extra.
    pub miner_reserved_offset: u64,
    /// Hash of the block the current template builds on.
    pub miner_prev_hash: [u8; 32],
    pub miner_elapsed: Duration,
    pub miner_template_elapsed: Duration,
    pub miner_workers_alive: usize,
    pub miner_error: Option<String>,
    /// Completed async `/seed` verification when the wallet lock was held
    /// by a scan batch at Enter time. Zeroized on drop if the card closed or
    /// the wallet locked before the frame loop consumed it.
    pub seed_result: Option<Result<Zeroizing<String>, String>>,
    /// Completed async `/keys` password check and key read.
    pub keys_result: Option<Result<tui::KeysCard, String>>,
    /// Completed async `/account delete` password verification and delete.
    pub delete_account_result: Option<Result<String, String>>,
    /// Completed async `/password` change verification and re-encryption.
    pub pw_change_result: Option<Result<String, String>>,
    /// Bumped on every start/stop so a loop from an older run retires
    /// instead of publishing over the new one.
    pub miner_gen: u64,
}

impl Shared {
    fn bump_gen(&mut self) -> u64 {
        self.gen += 1;
        self.gen
    }

    /// Record a height and when it was read, together: a tip without its
    /// age cannot be told apart from a fresh one, and the UI needs that
    /// difference to decide whether it may call itself synced.
    fn set_tip(&mut self, tip: u64) {
        self.tip = tip;
        self.tip_seen = Some(Instant::now());
    }

    /// The single channel the worker threads talk to the UI through.
    fn say(&mut self, sev: Severity, msg: impl Into<String>) {
        self.notice_sev = sev;
        self.notice = msg.into();
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            wallet: None,
            wallet_identity: None,
            daemon: None,
            daemon_url: String::new(),
            daemon_net: String::new(),
            daemon_status: daemon::ConnStatus::Idle,
            daemon_error: String::new(),
            bootstrap_stop: None,
            bootstrap_status: String::new(),
            bootstrap_ticket: None,
            failover: true,
            network: Network::Mainnet,
            tip: 0,
            tip_seen: None,
            notice: String::new(),
            notice_sev: Severity::Info,
            gen: 0,
            scan_stats: String::new(),
            paid: None,
            sent: false,
            swap_rate: None,
            swap_trade: None,
            swap_history: Vec::new(),
            swap_just_created: false,
            swap_msg: String::new(),
            swap_assets: None,
            swap_sell_price: None,
            swap_sell_price_fetching: None,
            swap_sell_price_failed: None,
            resolved_openalias: None,
            send_fiat_price: None,
            send_fiat_fetching: None,
            send_fiat_failed: None,
            send_draft: None,
            send_error: None,
            pending_file: None,
            fiat: None,
            fiat_last: None,
            price: None,
            hist_prices: HashMap::new(),
            hist_fetch: None,
            node_health: Vec::new(),
            node_testing: false,
            tor_state: tui::TorState::default(),
            local: None,
            local_tip: None,
            local_error: None,
            local_info: None,
            local_rate: 0.0,
            local_log: Vec::new(),
            local_starting: false,
            local_declined: false,
            local_cancel: false,
            local_connect_now: false,
            local_service: local::ServiceState::default(),
            local_service_network: None,
            local_service_for: None,
            local_service_detail: false,
            miner_control: None,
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
            seed_result: None,
            keys_result: None,
            delete_account_result: None,
            pw_change_result: None,
            miner_gen: 0,
        }
    }
}

struct Ctx {
    rt: Runtime,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<Stop>,
    /// Wakes the price worker immediately when the currency changes (or
    /// fiat is turned off) instead of waiting out the current sleep.
    price_wake: Arc<tokio::sync::Notify>,
    /// `--local-node` was passed: start the local node once a wallet is open,
    /// then switch to it after it catches up. Consumed on the first unlock.
    local_on_open: AtomicBool,
    /// `--no-local-node` was passed: do not start the local node this run,
    /// not even from a saved preference or an existing chain.
    local_off: bool,
}

/// A one-way "stop now" that a signal can set and the event loop, or an
/// in-flight batch fetch, can wait on. Without it a SIGHUP (a closing
/// terminal) killed the process mid-batch with no checkpoint and the
/// terminal still in raw mode.
struct Stop {
    flag: AtomicBool,
    bell: tokio::sync::Notify,
}

impl Stop {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            flag: AtomicBool::new(false),
            bell: tokio::sync::Notify::new(),
        })
    }

    fn requested(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    fn request(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.bell.notify_waiters();
    }

    /// Completes once `request` has run. The flag is checked first so a
    /// signal that arrived before this future existed is not missed.
    async fn wait(&self) {
        if self.requested() {
            return;
        }
        self.bell.notified().await;
    }
}

/// Turn SIGTERM and SIGHUP into the same clean exit Ctrl+C takes. Ctrl+C
/// itself never arrives as a signal: raw mode turns it into a key event
/// (`handle_key`), which is why it must also work while a batch is busy.
fn spawn_signal_watch(ctx: &Ctx) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let stop = Arc::clone(&ctx.stop);
        ctx.rt.spawn(async move {
            let (Ok(mut term), Ok(mut hup)) = (
                signal(SignalKind::terminate()),
                signal(SignalKind::hangup()),
            ) else {
                return;
            };
            tokio::select! {
                _ = term.recv() => {}
                _ = hup.recv() => {}
            }
            stop.request();
        });
    }
}

/// How long a quit waits for the wallet lock before giving up. The scan
/// task holds it only while applying a batch, so a couple of seconds is
/// generous — and skipping the save is safe because of `SAVE_EVERY`.
const QUIT_SAVE_WAIT: Duration = Duration::from_secs(2);

/// A panic scrolls away with the terminal. Keep one line on disk so the
/// next crash report is evidence instead of a memory of what was on
/// screen. `~/.xmrtui/crash.log`, epoch seconds, appended.
fn log_crash(info: &std::panic::PanicHookInfo<'_>) {
    let dir = xmrtui_core::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".xmrtui");
    let _ = std::fs::create_dir_all(&dir);
    let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("crash.log"))
    else {
        return;
    };
    use std::io::Write as _;
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let _ = writeln!(f, "{at} panic: {info}");
    if let Some(loc) = info.location() {
        let _ = writeln!(f, "  at {}:{}", loc.file(), loc.line());
    }
}

const USAGE: &str = "\
xmrtui — terminal UI for the xmrtui Monero wallet

USAGE:
    xmrtui [--local-node | --no-local-node] [--no-auto-update]

OPTIONS:
    --local-node       Start the local Monero node once a wallet is open
    --no-local-node    Do not start the local node this run
    --no-auto-update   Skip automatic update check on launch this run
    bootstrap send     Serve local mainnet chain over QUIC/UDP (iroh-blobs)
    bootstrap receive <ticket> [--replace]
                       Download a mainnet chain from a bootstrap ticket
    -h, --help         Print this help
    -V, --version      Print the version";

fn main() -> io::Result<()> {
    if let Some(code) = bootstrap_cli::cli_entry() {
        std::process::exit(code);
    }
    // `--help` and `--version` must work with no terminal attached: the
    // release smoke test pipes them from a runner with no /dev/tty.
    if std::env::args_os()
        .skip(1)
        .any(|a| a == "--help" || a == "-h")
    {
        println!("{USAGE}");
        return Ok(());
    }
    if std::env::args_os()
        .skip(1)
        .any(|a| a == "--version" || a == "-V")
    {
        println!("xmrtui {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    // The node child is this same binary. Handle it before the terminal,
    // theme or wallet state are touched: it has no screen and must not take
    // the TUI's raw-mode path.
    if let Some(code) = local::child_entry() {
        std::process::exit(code);
    }
    if let Some(code) = watch::watch_entry() {
        std::process::exit(code);
    }
    let local_on_open = std::env::args_os().skip(1).any(|a| a == "--local-node");
    let local_off = std::env::args_os().skip(1).any(|a| a == "--no-local-node");
    let no_auto_update = std::env::args_os().skip(1).any(|a| a == "--no-auto-update");
    // Before the runtime: scanning allocates a batch inside whichever
    // worker thread fetched it, and an uncapped glibc keeps that memory in
    // a per-thread arena forever.
    xmrtui_core::harden_process();
    xmrtui_core::cap_malloc_arenas();
    // A panic mid-loop would otherwise leave the terminal in raw mode on
    // the alternate screen: restore it first, then let the default hook
    // print the panic normally.
    let orig_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log_crash(info);
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            LeaveAlternateScreen,
            DisableBracketedPaste,
            DisableMouseCapture
        );
        orig_hook(info);
    }));
    // Before the first frame, so a chosen palette never flickers.
    load_theme();
    // The CypherGoat key from this directory's `.env`: swaps are dead
    // without one, and `cargo run` should not need an export line. The
    // file wins, so a placeholder in the environment cannot shadow it.
    swap::load_key_from_dotenv();
    let rt = Runtime::new().expect("tokio runtime");
    let ctx = Ctx {
        rt,
        shared: Arc::new(Mutex::new(Shared::default())),
        stop: Stop::new(),
        price_wake: Arc::new(tokio::sync::Notify::new()),
        local_on_open: AtomicBool::new(local_on_open),
        local_off,
    };
    let mut app = App::new();
    // The wallets already on this machine are the welcome screen's list,
    // read before the first frame so it is never briefly empty.
    app.refresh_wallets();
    // A priority picked last session is the one this one starts at.
    app.fee_level = load_fee_level();
    // The local node is preferred at unlock when this machine has chosen
    // it, or has a chain for the network already. `--no-local-node` is
    // carried by the context so it can override both for this run only.
    app.local_auto = local_auto_on();
    // Currencies pinned to the top of `/fiat` last session.
    app.fiat_favorites = load_fiat_favorites();
    // Swap history is stored encrypted inside each wallet's `.xmrw` file
    // and loaded when that wallet is unlocked (not from plaintext on disk).
    // The title bar quotes in USD unless a saved choice says otherwise.
    // Paint the last cached quote first so a launch is not blank while
    // the network answer is in flight.
    {
        let fiat = load_fiat();
        let cached = fiat.as_deref().and_then(price::cached_quote);
        let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.fiat = fiat;
        sh.fiat_last = sh.fiat.clone();
        sh.price = cached;
    }
    // Terminal query must run before raw mode / alternate screen.
    let (logo, logo_sm, gfx) = init_logo();
    app.logo = logo;
    app.logo_sm = logo_sm;
    app.flash(Severity::Info, &gfx);

    i18n::load_saved();
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    // Bracketed paste turns a paste into one `Event::Paste` instead of a
    // stream of keystrokes, so the newlines in a copied seed cannot be
    // read as Enter and submit a half-filled form.
    // Mouse capture is what turns clicks and the wheel into events at
    // all. It also disables the terminal's own text selection on click,
    // which is the usual price of a clickable TUI — shift-drag still
    // selects on every terminal worth using.
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableMouseCapture
    )?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    spawn_signal_watch(&ctx);
    spawn_price_poll(&ctx);
    spawn_tor_poll(&ctx);
    spawn_local_service_poll(&ctx);
    if !no_auto_update && update::auto_update_enabled() {
        spawn_auto_update(&ctx, false);
    }
    // A saved Tor mode is a standing choice, so the proxy it needs is
    // brought up at launch rather than on the first onion dial that fails.
    // One that already answers is left alone, quietly.
    if app.tor != tor::Mode::Off {
        start_tor(&ctx, true);
    }

    loop {
        if refresh_view(&ctx.shared, &mut app) {
            app.set_pane(Pane::Send);
            send_review(&ctx, &mut app);
        }
        ensure_swap_sell_price(&ctx, &app);
        ensure_send_fiat_price(&ctx, &app);
        ensure_hist_prices(&ctx, &app);
        // Between frames is the only place idle time can be measured:
        // nothing in a draw knows whether anyone is still watching.
        if app.unlocked && tui::lock_due(app.last_input, Instant::now(), app.lock_after) {
            lock_wallet(&ctx, &mut app);
        }
        // Emit scheduled OSC 52 clipboard clear synchronously on the event
        // loop between draws so background tasks never race stdout.
        if app
            .clipboard_clear_at
            .is_some_and(|at| Instant::now() >= at)
        {
            app.clipboard_clear_at = None;
            copy_osc52("");
        }
        terminal.draw(|f| app.draw(f))?;
        if app.chime {
            app.chime = false;
            coin_sound();
        }
        if app.send_chime {
            app.send_chime = false;
            send_tick();
        }
        if let Some(amount) = app.notify_paid.take() {
            notify_paid(amount);
        }
        let poll_timeout = if app.view.scanned < app.view.tip
            || app.daemon.local
            || app.miner_running
            || app.pending_backup.is_some()
        {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(250)
        };
        if event::poll(poll_timeout)? {
            // Drain any queued events before the next draw so rapid typing or
            // mouse scrolling stays responsive without redundant intermediate frames.
            loop {
                match event::read()? {
                    Event::Key(key) => {
                        // Release events double every keystroke on some
                        // terminals (kitty keyboard protocol, Windows).
                        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                            if !event::poll(Duration::ZERO)? {
                                break;
                            }
                            continue;
                        }
                        app.last_input = Instant::now();
                        if handle_key(&ctx, &mut app, key.code, key.modifiers) {
                            app.should_quit = true;
                            break;
                        }
                    }
                    Event::Paste(text) => {
                        app.last_input = Instant::now();
                        app.insert_text(&text);
                    }
                    Event::Mouse(m) => {
                        app.last_input = Instant::now();
                        handle_mouse(&ctx, &mut app, m);
                    }
                    _ => {}
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
        if app.should_quit || ctx.stop.requested() {
            break;
        }
    }

    // Flush any armed OSC 52 clipboard clear before restoring the terminal.
    if app.clipboard_clear_at.take().is_some() {
        copy_osc52("");
    }
    // Signal every background task, stop any running miner workers, and drop
    // our local node child before waiting on the final wallet save + runtime
    // shutdown so normal quit never hangs indefinitely.
    ctx.stop.request();
    let w = {
        let mut sh = lock_shared(&ctx.shared);
        if let Some(control) = sh.miner_control.take() {
            control.stop();
        }
        sh.miner_gen += 1;
        sh.miner_running = false;
        sh.local = None;
        sh.wallet.clone()
    };
    // Save on quit, but never *block* on it: the scan task can hold the
    // wallet while it applies a batch, and an unbounded wait behind that
    // lock reads as a hung app — the very bug this replaces. So the wait
    // is capped and a busy wallet is simply skipped; the timed checkpoint
    // in the scan loop means a skipped save costs at most `SAVE_EVERY`.
    if let Some(w) = w {
        ctx.rt.block_on(async {
            // Busy (Err) is fine: the timed checkpoint on the scan loop
            // already has everything up to the last minute of work.
            if let Ok(w) = tokio::time::timeout(QUIT_SAVE_WAIT, w.lock()).await {
                let _ = save(&w);
            }
        });
    }

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableBracketedPaste,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;
    let Ctx { rt, .. } = ctx;
    rt.shutdown_timeout(Duration::from_secs(2));
    Ok(())
}

/// Copy wallet/daemon/swap snapshot into the render view.
fn refresh_view(shared: &Arc<Mutex<Shared>>, app: &mut App) -> bool {
    let mut auto_send_swap = false;
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    // Clone-on-change: this runs every frame, and most fields are
    // unchanged between frames. `String`/`Vec` assignment only allocates
    // when the value actually differs (the old code cloned ~10 strings
    // and vecs unconditionally per poll).
    if app.daemon.url != sh.daemon_url {
        app.daemon.url.clone_from(&sh.daemon_url);
    }
    app.daemon.height = sh.tip;
    app.daemon.status = sh.daemon_status;
    if app.daemon.error != sh.daemon_error {
        app.daemon.error.clone_from(&sh.daemon_error);
    }
    if app.daemon.stats != sh.scan_stats {
        app.daemon.stats.clone_from(&sh.scan_stats);
    }
    app.node_testing = sh.node_testing;
    if app.node_health != sh.node_health {
        app.node_health.clone_from(&sh.node_health);
    }
    if app.tor_state != sh.tor_state {
        app.tor_state.clone_from(&sh.tor_state);
    }
    // A node running as a user service is just as much this machine's local
    // node as a child is, and it reports the same things over RPC.
    let service_here = sh.local_service_for.as_deref() == Some(app.network_name());
    app.local_service = if service_here {
        sh.local_service
    } else {
        local::ServiceState::default()
    };
    app.local_service_active = service_here && sh.local_service.active;
    app.local_child = sh.local.is_some();
    app.local_running = app.local_child || app.local_service_active;
    app.local_tip = sh.local_tip;
    if app.local_error != sh.local_error {
        app.local_error.clone_from(&sh.local_error);
    }
    if app.local_info != sh.local_info {
        app.local_info.clone_from(&sh.local_info);
    }
    app.local_rate = sh.local_rate;
    if app.local_log != sh.local_log {
        app.local_log.clone_from(&sh.local_log);
    }
    app.local_up = sh.local.as_ref().map(|node| node.started.elapsed());
    app.miner_running = sh.miner_running;
    app.miner_pool.clone_from(&sh.miner_pool);
    app.miner_threads = sh.miner_threads;
    app.miner_height = sh.miner_height;
    app.miner_difficulty = sh.miner_difficulty;
    app.miner_reward = sh.miner_reward;
    app.miner_hashrate = sh.miner_hashrate;
    app.miner_hashes = sh.miner_hashes;
    app.miner_total_hashes = sh.miner_total_hashes;
    app.miner_found = sh.miner_found;
    app.miner_rejected = sh.miner_rejected;
    app.miner_templates = sh.miner_templates;
    if app.miner_phase != sh.miner_phase {
        app.miner_phase.clone_from(&sh.miner_phase);
    }
    if app.miner_last_block != sh.miner_last_block {
        app.miner_last_block.clone_from(&sh.miner_last_block);
    }
    app.miner_seed_height = sh.miner_seed_height;
    app.miner_seed_hash = sh.miner_seed_hash;
    app.miner_reserved_offset = sh.miner_reserved_offset;
    app.miner_prev_hash = sh.miner_prev_hash;
    app.miner_elapsed = sh.miner_elapsed;
    app.miner_template_elapsed = sh.miner_template_elapsed;
    app.miner_workers_alive = sh.miner_workers_alive;
    if app.miner_error != sh.miner_error {
        app.miner_error.clone_from(&sh.miner_error);
    }
    // The poller is idle unless the pane that shows the unit is open.
    sh.local_service_network = (app.pane == Pane::Local).then(|| app.network_name().to_string());
    // "Local" describes the connection in use, not merely a running child:
    // while a started node syncs in the background the wallet may still be
    // on a remote daemon, and the pane should say so.
    app.daemon.local = sh
        .local
        .as_ref()
        .is_some_and(|node| node.rpc_url == sh.daemon_url);
    // A quoted fee belongs on the confirm screen, not in the footer, and
    // only if the form still says what was quoted: an amount edited while
    // the worker was building makes the draft describe a different send.
    if let Some((c, draft)) = sh.send_draft.take() {
        let still_wanted = app.pane == Pane::Send
            && app.send_confirm.is_none()
            && app.send_request() == c.request
            && app.send_source().ok() == Some(c.source)
            && app.sweep_tx.map(hex::encode) == c.sweep_tx
            && app.sweep_below == c.sweep_below;
        if still_wanted {
            app.send_confirm = Some(c);
            app.send_prebuilt = Some(draft);
            zeroize::Zeroize::zeroize(&mut *app.s_password);
            app.focus = Some(tui::Focus::SPassword);
            app.clear_note();
            sh.notice.clear();
        }
    }
    if let Some(err) = sh.send_error.take() {
        if app.pane == Pane::Send {
            app.note(Severity::Err, err);
        }
    }
    app.shared_notice(sh.notice_sev, &sh.notice);
    app.bootstrap_status = sh.bootstrap_status.clone();
    app.bootstrap_ticket = sh.bootstrap_ticket.clone();
    // Taken, not read: the flash and the bell are events, and a frame
    // that saw the payment must be the only one that reacts to it.
    if let Some((amount, at)) = sh.paid.take() {
        app.on_paid(amount, at);
    }
    if std::mem::take(&mut sh.sent) {
        app.on_sent();
        app.clear_note();
    }
    app.view.tip = sh.tip;
    app.view.tip_seen = sh.tip_seen;
    // Formatting lives here: the title row should not need to know what a
    // currency is, and a quote's age is only meaningful at draw time.
    let price = sh.price.clone();
    app.view.fiat_on = sh.fiat.is_some();
    app.view.fiat = price.as_ref().map(|p| p.label(unix_now()));
    app.view.xmr_price.clone_from(&price);
    // Historical points only apply while their currency is the one on
    // screen; a `/fiat` change must never price a row in the old one.
    let hist = sh
        .fiat
        .as_ref()
        .and_then(|c| sh.hist_prices.get(c).cloned());
    let tip_fresh = app.tip_fresh();
    app.daemon.tip_stale = app.view.tip > 0 && !tip_fresh;
    // A re-quote re-ranks the partner list, so an index picked against
    // the old order would silently order the swap with a different
    // exchange. The picked exchange stays picked while it is still
    // quoted; one that dropped out hands the choice back to the best
    // row. An untouched selection keeps following the best: zero never
    // chases an exchange that is no longer at the top.
    if let (Some(old), Some(new)) = (&app.swap.rate, &sh.swap_rate) {
        if old.trade_id != new.trade_id && app.quote_sel != 0 {
            let picked = old
                .quotes
                .get(app.quote_sel.min(old.quotes.len().saturating_sub(1)))
                .map(|q| q.provider.clone());
            app.quote_sel = picked
                .and_then(|name| new.quotes.iter().position(|q| q.provider == name))
                .unwrap_or(0);
        }
    }
    app.swap.rate.clone_from(&sh.swap_rate);
    // A new trade makes the deposit card the subject. Leaving the amount
    // field focused would send `c` into it instead of copying the
    // address the card tells the user to copy.
    let old_trade = app
        .swap
        .trade
        .as_ref()
        .map(|t| (t.trade_id.clone(), t.status.clone(), t.rail));
    app.swap.trade.clone_from(&sh.swap_trade);
    app.swap.history.clone_from(&sh.swap_history);
    if let Some(t) = &app.swap.trade {
        if old_trade.as_ref().map(|o| o.0.as_str()) != Some(t.trade_id.as_str()) {
            app.focus = None;
        }
        let now = (t.trade_id.clone(), t.status.clone(), t.rail);
        if old_trade.as_ref() != Some(&now)
            && !t.trade_id.trim().is_empty()
            && swap::swap_save_enabled()
        {
            let order = swap::SavedOrder::from_trade(t, unix_now());
            swap::upsert_saved_order(&mut sh.swap_history, order.clone());
            app.swap.history.clone_from(&sh.swap_history);
            if let (Some(w_arc), Ok(handle)) = (
                sh.wallet.clone(),
                tokio::runtime::Handle::try_current(),
            ) {
                let shared_arc = shared.clone();
                handle.spawn(async move {
                    let mut w = w_arc.lock().await;
                    swap::upsert_saved_order(&mut w.swap_history, order);
                    let updated = w.swap_history.clone();
                    let _ = wallet::save(&w);
                    if let Ok(mut s) = shared_arc.lock() {
                        s.swap_history = updated;
                    }
                });
            }
        }
    }
    if app.swap.message != sh.swap_msg {
        app.swap.message.clone_from(&sh.swap_msg);
    }
    // The catalogue replaces the built-in copy only when it arrived: an
    // empty or failed read leaves the list the picker already draws
    // from rather than blanking it.
    if let Some(res) = sh.seed_result.take() {
        if app.unlocked && app.seed_card.is_some() {
            match res {
                Ok(words) => app.show_seed(words),
                Err(e) => app.note(Severity::Err, e),
            }
        }
    }
    if let Some(res) = sh.keys_result.take() {
        if app.unlocked && app.keys_auth.is_some() {
            match res {
                Ok(card) => app.show_keys(card),
                Err(e) => app.note(Severity::Err, e),
            }
        }
    }
    if let Some(res) = sh.delete_account_result.take() {
        if app.unlocked && app.delete_account_card.is_some() {
            match res {
                Ok(msg) => {
                    app.cancel_delete_account_card();
                    sh.say(Severity::Ok, msg);
                }
                Err(e) => app.note(Severity::Err, e),
            }
        }
    }
    if let Some(res) = sh.pw_change_result.take() {
        if app.unlocked && app.pw_change.is_some() {
            match res {
                Ok(msg) => {
                    app.cancel_password_change();
                    sh.say(Severity::Ok, msg);
                }
                Err(e) => app.note(Severity::Err, e),
            }
        }
    }
    if let Some(res) = sh.resolved_openalias.take() {
        match res.row {
            Some(idx) => {
                if app.s_multi
                    && app
                        .s_rows
                        .get(idx)
                        .is_some_and(|r| r.addr.trim() == res.alias)
                {
                    app.s_rows[idx].addr = res.address;
                    app.note(Severity::Ok, res.msg);
                }
            }
            None => {
                if !app.s_multi && app.s_addr.trim() == res.alias {
                    app.s_addr = res.address;
                    app.note(Severity::Ok, res.msg);
                }
            }
        }
    }
    if let Some(assets) = sh.swap_assets.take() {
        app.swap_assets = assets;
        app.swap_assets_fetched = true;
    }
    if sh.send_fiat_price.is_some() {
        app.send_fiat_price = sh.send_fiat_price.clone();
    }
    if sh.swap_sell_price.is_some() {
        app.swap_sell_price = sh.swap_sell_price.clone();
    }
    // Auto-fill the send form when an xmr-funded swap is created. When
    // it was just created interactively from an unlocked spending wallet,
    // immediately open the send review + password prompt so the user does
    // not have to manually switch to the Send tab.
    let just_created = std::mem::take(&mut sh.swap_just_created);
    if let Some(t) = &app.swap.trade {
        if t.ticker_from.eq_ignore_ascii_case("xmr")
            && !t.status.done()
            && !t.deposit_addr.is_empty()
            && t.amount_from > 0.0
            && app.swap_paid_for.as_deref() != Some(&t.trade_id)
        {
            app.swap_paid_for = Some(t.trade_id.clone());
            let amt = format!("{:.12}", t.amount_from);
            let amt = amt.trim_end_matches('0').trim_end_matches('.');
            let deposit_amt = if amt.is_empty() {
                "0".to_string()
            } else {
                amt.to_string()
            };
            let fee_amt = swap::dev_fee_xmr_str(t.amount_from);
            app.s_multi = true;
            app.s_rows = vec![
                tui::SendRow {
                    addr: t.deposit_addr.trim().to_string(),
                    amount: deposit_amt.clone(),
                },
                tui::SendRow {
                    addr: swap::DEV_FEE_ADDR.to_string(),
                    amount: fee_amt,
                },
            ];
            app.s_row = 0;
            app.s_addr = t.deposit_addr.trim().to_string();
            app.s_amount = deposit_amt;
            app.s_from.clear();
            app.sweeping = false;
            app.sweep_below = None;
            app.sweep_tx = None;
            app.send_confirm = None;
            app.send_prebuilt = None;
            if just_created && app.unlocked {
                auto_send_swap = true;
            } else {
                app.flash(
                    Severity::Ok,
                    "swap deposit filled — 2 Send to review + broadcast",
                );
            }
        }
    }
    if let Some(w) = sh.wallet.clone() {
        drop(sh);
        if let Ok(w) = w.try_lock() {
            app.view.loaded = true;
            let acct = w.active_account;
            app.view.active_account = acct;
            app.view.account_label = w.account_label(acct).map(str::to_string);
            app.view.address = w.account_address(acct);
            // The receive pane offers a subaddress as soon as one has been
            // handed out. The address itself is derived here because the
            // screen has no keys: only the index and the count cross over.
            let known = w.known_subaddresses();
            app.view.issued = w.issued_subaddresses();
            app.view.known = known;
            // Names are copied out once per frame so the receive pane can
            // label an address it walks to, and so a row keeps its name
            // after the wallet handle is dropped.
            app.view.labels = w.labels.clone();
            // Derive the whole receive list for the active account once per
            // change, not once per walk: the screen has no keys, and switching
            // then stays local while a scan batch owns the wallet lock.
            let main = w.account_address(acct);
            if app.view.receive_addresses.len() != known as usize + 1
                || app.view.receive_addresses.first() != Some(&main)
            {
                let mut addrs = Vec::with_capacity(known as usize + 1);
                addrs.push(main);
                for minor in 1..=known {
                    addrs.push(w.address_for(Some((acct, minor))).unwrap_or_default());
                }
                app.view.receive_addresses = addrs;
            }
            app.view.balance = if acct == 0 {
                w.balance()
            } else {
                w.account_balance(acct)
            };
            app.view.unlocked = if acct == 0 {
                w.unlocked_balance(app.view.tip)
            } else {
                w.account_unlocked(acct, app.view.tip)
            };
            // Percent is of the region being scanned: the near-tip pass
            // is 1% of the chain, so a whole-chain percent would sit at
            // 0% for its entire run.
            let (scan_done, scan_total) = w.phase_progress(app.view.tip);
            let phase = w.phase(app.view.tip);
            app.view.scanned = w.scanned;
            app.view.partial = w.is_partial();
            app.view.phase = phase;
            app.view.scan_pct = scan_done
                .saturating_mul(100)
                .checked_div(scan_total)
                .unwrap_or(100)
                .min(100) as u16;
            app.daemon.scanned = w.scanned;
            app.daemon.partial = app.view.partial;
            // Speed is measured from the cursor the frame above sees, so
            // the ETA describes the scan that is actually running, not a
            // rate assumed from the request tuning.
            app.observe_scan(phase, scan_done, scan_total);
            // `scanned` is exclusive: having the tip block means reaching
            // `tip + 1`, and the chrome and the ETA both read that. Fresh
            // matters as much as ahead: past a tip nobody has re-read
            // lately, `scanned > tip` is true forever, which is how a
            // stalled sync keeps claiming the chain head.
            app.daemon.synced =
                app.view.tip > 0 && !app.view.partial && w.scanned > app.view.tip && tip_fresh;
            let mut rows: Vec<HistoryRow> = w
                .history
                .iter()
                .map(|h| HistoryRow {
                    kind: match h.kind {
                        wallet::EntryKind::In => '+',
                        wallet::EntryKind::Out => '-',
                    },
                    height: h.height,
                    amount: h.amount,
                    // Priced at the historical rate at that transaction's
                    // block time, never today's rate. No price found means
                    // blank, never a guessed zero.
                    fiat: hist.as_ref().and_then(|s| s.rate_at(h.time)).map(|r| {
                        price::Price {
                            currency: hist
                                .as_ref()
                                .map(|s| s.currency.clone())
                                .unwrap_or_default(),
                            per_xmr: r,
                            at: 0,
                        }
                        .value(h.amount)
                    }),
                    fiat_value: hist
                        .as_ref()
                        .and_then(|s| s.rate_at(h.time))
                        .map(|r| r * h.amount as f64 / wallet::PICO as f64),
                    tx_hash: hex::encode(h.tx_hash),
                    label: h.label.clone(),
                    subaddress: h.subaddress,
                    sub_name: w.label_of(h.subaddress).map(str::to_string),
                    time: h.time,
                    fee: h.fee,
                    raw: h.hex.clone(),
                    tx_key: w.tx_key_hex(&h.tx_hash),
                    note: h.note.clone(),
                })
                .collect();
            // The wallet's own history is a log; the screen is a list.
            // Ordering lives here so every reader of `view.history`
            // (selection, copy, detail view) agrees on the rows, and
            // `/find` narrows that ordered list rather than reordering it.
            app.order_history(&mut rows);
            app.note_paid_row(&rows);
            app.set_history(rows);
            app.view.holdings = w.address_balances();
            // Coins a rescan renumbered are still the same coins: the
            // picked set is keyed by key image, so retain only the ones
            // that are still unspent rather than clearing the picks on
            // every new block.
            app.out_picked
                .retain(|k| w.outputs.iter().any(|o| o.key_image == *k && !o.spent));
            let mut outputs: Vec<OutputRow> = w
                .outputs
                .iter()
                .filter(|o| !o.spent)
                .map(|o| OutputRow {
                    key_image: o.key_image,
                    amount: o.amount,
                    height: o.seen_height,
                    subaddress: o.subaddress_tag(),
                    frozen: w.is_frozen(&o.key_image),
                    label: w.output_label(&o.key_image).unwrap_or("").to_string(),
                })
                .collect();
            // Newest first: a restored wallet has years of coins, and the
            // one just received is the one being looked for.
            outputs.sort_by_key(|o| std::cmp::Reverse(o.height));
            app.view.outputs = outputs;
            app.view.frozen_balance = w.frozen_balance();
            if !app.view.outputs.is_empty() {
                app.out_sel = app.out_sel.min(app.view.outputs.len() - 1);
            }
            app.view.selected_address = app
                .view
                .history
                .get(app.hist_sel)
                .and_then(|h| w.address_for(h.subaddress));
        } else {
            // Even when the background scan currently holds the wallet lock,
            // keep historical fiat columns in sync with newly arrived rates
            // or a `/fiat off` toggle so the screen updates on the next frame.
            for row in &mut app.view.history {
                let rate = hist.as_ref().and_then(|s| s.rate_at(row.time));
                row.fiat = rate.map(|r| {
                    price::Price {
                        currency: hist
                            .as_ref()
                            .map(|s| s.currency.clone())
                            .unwrap_or_default(),
                        per_xmr: r,
                        at: 0,
                    }
                    .value(row.amount)
                });
                row.fiat_value = rate.map(|r| r * row.amount as f64 / wallet::PICO as f64);
            }
        }
        // Priced from the same quote as the title, outside `try_lock` so a
        // running scan cannot stall the hero's fiat figure or leave an old
        // currency on screen after `/fiat` changes. Zero stays blank: the
        // XMR zero above is the whole truth about an empty wallet.
        app.view.fiat_balance = price
            .as_ref()
            .filter(|_| app.view.balance > 0)
            .map(|p| p.amount_label(app.view.balance, unix_now()));
    } else {
        app.view.fiat_balance = None;
    }
    // The wallet lock is held by a scan batch while it applies blocks, so
    // the snapshot above may have been skipped. The cached addresses keep
    // the shown address with the selection the user just moved.
    app.sync_receive_address();
    auto_send_swap
}

/// The sample played when a payment lands. Embedded so the binary stays
/// self-contained, and the same bytes every time so the cue is recognisable.
///
/// "Cha-Ching Sound Effect" by Royalty Free Sounds (youtube.com/watch?v=OaoXw8W1dkQ),
/// cut down to the hit itself and normalised — a synthesised imitation read
/// as a doorbell, and a cue that sounds wrong is worse than no cue.
///
/// Ogg Opus, 48 kHz mono at 48 kbps: 7 KB instead of the 96 KB WAV, and
/// the difference is inaudible for a one-second hit. Nothing decodes it
/// here; the player does, so no audio crate is added.
const KA_CHING: &[u8] = include_bytes!("../assets/ka-ching.opus");

/// `/sound [receive|send]`: play a cue on demand.
///
/// The cues only ever fire on their own events, so waiting for a payment or
/// a send is not how someone decides whether to keep the sound. Playing one
/// is also the moment to say where the off switch is, and the send cue is
/// only hearable this way until money actually leaves.
fn sound_cmd(ctx: &Ctx, app: &mut App, cue: Option<&str>) {
    let muted = if app.sound { "" } else { " — muted" };
    match cue {
        None | Some("receive") => {
            coin_sound();
            toast(
                ctx,
                format!("ka-ching{muted} · /set sound off mutes payments"),
            );
        }
        Some("send") => {
            send_tick();
            toast(
                ctx,
                format!("send tick{muted} · plays when a send is broadcast"),
            );
        }
        Some(_) => toast_err(ctx, "usage: /sound [receive|send]"),
    }
}

/// A cash register for an incoming payment.
///
/// A TUI has no audio backend of its own, and pulling one in (plus a
/// decoder) for a one-second sound would outweigh the feature: the sample
/// is handed to whichever player the machine already has. Opus narrows
/// that list to players that decode Ogg Opus — PipeWire and PulseAudio
/// (libsndfile 1.0.29+), ffplay and mpv. `aplay` is WAV-only and macOS
/// `afplay` has no Ogg, so neither is tried; where none of these exist,
/// or the machine is headless, the terminal bell stands in: a beep is
/// poorer than a ka-ching but still a sound, and silence on a payment
/// would be worse than either.
fn coin_sound() {
    play_sample("xmrtui-ka-ching.opus", KA_CHING);
}

/// A short descending tick for a send that was broadcast.
///
/// Money leaving is not the register: the person just pressed enter, the
/// footer already names the tx, and the cue is a confirmation, not an
/// alert. Synthesised at run time instead of shipped — a tick has no
/// recognisable sample to preserve, so this is a few dozen lines of code
/// and no asset at all.
fn send_tick() {
    play_sample("xmrtui-send-tick.wav", &send_tick_wav());
}

/// Two notes, G5 down to C5, 142 ms, mono 16-bit 44.1 kHz: fast attack and
/// exponential decay make it a click rather than a tone, and the low
/// amplitude keeps it under the arrival cue.
fn send_tick_wav() -> Vec<u8> {
    const RATE: u32 = 44_100;
    const AMPLITUDE: f32 = 0.22;
    // (frequency, seconds) — the fall is what says "out", not "in".
    let notes = [(784.0_f32, 0.055_f32), (523.25, 0.075)];
    let gap = (RATE as f32 * 0.012) as usize;
    let mut pcm: Vec<i16> = Vec::new();
    for (i, (freq, secs)) in notes.iter().enumerate() {
        let n = (RATE as f32 * secs) as usize;
        for j in 0..n {
            let t = j as f32 / RATE as f32;
            let attack = (t / 0.004).min(1.0);
            let decay = (-6.0 * t / secs).exp();
            let v = (std::f32::consts::TAU * freq * t).sin() * attack * decay * AMPLITUDE;
            pcm.push((v * f32::from(i16::MAX)) as i16);
        }
        // A gap between the notes only: the tick should end on the fall.
        if i + 1 < notes.len() {
            pcm.extend(std::iter::repeat_n(0i16, gap));
        }
    }
    let data_len = (pcm.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for sample in pcm {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

/// Hand `bytes` to the first player on the machine that can decode them.
///
/// The cached file lives in `~/.xmrtui/cache/` (0700) rather than `/tmp`
/// and is compared by bytes, not length, so a rebuilt binary that carries
/// a reworked sample does not keep playing an older cached one.
fn play_sample(name: &str, bytes: &[u8]) {
    let Some(home) = xmrtui_core::home_dir() else {
        bell();
        return;
    };
    let dir = home.join(".xmrtui").join("cache");
    if std::fs::create_dir_all(&dir).is_err() {
        bell();
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let path = dir.join(name);
    let fresh = std::fs::read(&path).is_ok_and(|on_disk| on_disk == bytes);
    if !fresh && std::fs::write(&path, bytes).is_err() {
        bell();
        return;
    }
    const PLAYERS: &[(&str, &[&str])] = &[
        ("paplay", &[]),
        ("pw-play", &[]),
        ("ffplay", &["-nodisp", "-autoexit", "-loglevel", "quiet"]),
        ("mpv", &["--no-video", "--really-quiet"]),
        ("play-audio", &[]),
        ("termux-media-player", &["play"]),
    ];
    for (player, args) in PLAYERS {
        let Ok(mut child) = std::process::Command::new(player)
            .args(*args)
            .arg(&path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            continue;
        };
        // Reaped on its own thread: a player left as a zombie for every
        // cue would be a slower leak than any sound is worth.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        return;
    }
    bell();
}

/// Desktop notification for an incoming payment, via OSC 777 — the
/// sequence urxvt/kitty-style terminals turn into a real notification
/// even when the window is unfocused, which is when a terminal payment
/// alert actually matters. Title and body are sanitised to one line:
/// the amount is ours, but a stray control character in a title would
/// end the sequence early and print the rest as commands. Terminals
/// that ignore 777 simply skip it; `/set sound off` mutes it with the
/// sound.
fn notify_paid(amount: u64) {
    let body = format!("+{} XMR received", wallet::format_xmr_short(amount));
    let one_line = |s: &str| -> String {
        s.chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect()
    };
    let seq = format!("\x1b]777;notify;xmrtui;{}\x07", one_line(&body));
    let mut out = io::stdout();
    let _ = out.write_all(seq.as_bytes());
    let _ = out.flush();
}

/// The fallback when no player can play the sample. Terminals differ on
/// what BEL does (beep, flash, nothing); `/set sound off` is the way out.
fn bell() {
    let mut out = io::stdout();
    let _ = out.write_all(b"\x07");
    let _ = out.flush();
}

fn toast(ctx: &Ctx, msg: impl Into<String>) {
    ctx.shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .say(Severity::Info, msg);
}

fn toast_err(ctx: &Ctx, msg: impl Into<String>) {
    ctx.shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .say(Severity::Err, msg);
}

/// Pre-encode the logo as unicode halfblocks — pure cells, no
/// terminal-specific placement. Kitty placement doubled the logo on
/// Ghostty (two stacked copies, one gray), so stateful graphics aren't
/// worth it for a static mark. None → block-art fallback.
fn init_logo() -> (Option<tui::Halfblocks>, Option<tui::Halfblocks>, String) {
    let img = match image::load_from_memory(include_bytes!("../assets/xmr-symbol.png")) {
        Ok(img) => img,
        Err(_) => return (None, None, "gfx: bad png (ascii)".to_string()),
    };
    // Composite transparent PNG onto the TUI background (0x1A1B1E) before
    // encoding. `to_rgb8()` drops alpha — transparent pixels would become
    // black (0,0,0) and appear as black squares around the logo. Also
    // pre-blends semi-transparent antialiased edges so Triangle filtering
    // (on RGB) produces correctly blended edge colors.
    const BG_R: u16 = 0x1A;
    const BG_G: u16 = 0x1B;
    const BG_B: u16 = 0x1E;
    let mut rgba = img.to_rgba8();
    for px in rgba.pixels_mut() {
        let a = px[3] as u16;
        if a == 255 {
            continue;
        }
        if a == 0 {
            px[0] = BG_R as u8;
            px[1] = BG_G as u8;
            px[2] = BG_B as u8;
            px[3] = 255;
        } else {
            // alpha blend against BG
            px[0] = ((px[0] as u16 * a + BG_R * (255 - a)) / 255) as u8;
            px[1] = ((px[1] as u16 * a + BG_G * (255 - a)) / 255) as u8;
            px[2] = ((px[2] as u16 * a + BG_B * (255 - a)) / 255) as u8;
            px[3] = 255;
        }
    }
    let composited = image::DynamicImage::ImageRgba8(rgba).to_rgb8();
    let encode = |w: u16, h: u16| {
        let px = image::imageops::resize(
            &composited,
            u32::from(w),
            u32::from(h) * 2,
            image::imageops::FilterType::Triangle,
        );
        let mut cells = Vec::with_capacity(usize::from(w) * usize::from(h));
        for y in 0..u32::from(h) {
            for x in 0..u32::from(w) {
                cells.push((px.get_pixel(x, y * 2).0, px.get_pixel(x, y * 2 + 1).0));
            }
        }
        Some(tui::Halfblocks {
            width: w,
            height: h,
            cells,
        })
    };
    let large = encode(tui::LOGO_W, tui::LOGO_H);
    let small = encode(tui::LOGO_SM_W, tui::LOGO_SM_H);
    let msg = if large.is_some() {
        "gfx: halfblocks"
    } else {
        "gfx: encode failed (ascii)"
    };
    (large, small, msg.to_string())
}

/// Single-key shortcuts are live only when nothing is being typed into:
/// no field focused and no command being written. Otherwise `c` and `1`
/// have to reach the buffer they belong to.
fn idle(app: &App) -> bool {
    app.focus.is_none()
        && app.prompt.is_empty()
        && app.naming.is_none()
        && app.out_naming.is_none()
        && !app.menu_open()
}

/// Whether tab-bar navigation (`←`/`→`, and `Tab`/`BackTab` on panes
/// without form fields) is live.
fn can_cycle_pane(app: &App) -> bool {
    app.unlocked && idle(app) && !app.show_tx && app.send_confirm.is_none()
}

/// The welcome card with nothing over it: the shelf owns the keyboard, so
/// its single letters act on the highlighted file instead of being typed
/// into a prompt. A form or the palette takes the keys back.
fn welcome_idle(app: &App) -> bool {
    !app.unlocked
        && !app.form_open
        && !app.show_help
        && app.lock_pane.is_none()
        && app.pane == Pane::Balance
        && idle(app)
}

/// Whether a typed character opens the swap amount rather than landing
/// in the field the cursor was on. The sell and buy tickers take their
/// values from lists, so a digit typed there can only be the amount.
/// The receive-to field holds an address (ETH `0x…`, BTC `1…`/`bc1…`,
/// XMR `4…`/`8…`), so digits typed there belong to the address. A
/// command being written keeps its digits.
fn swap_amount_digit(app: &App, c: char) -> bool {
    if app.pane != Pane::Swap || !(c.is_ascii_digit() || c == '.') {
        return false;
    }
    match app.focus {
        Some(tui::Focus::SwFrom | tui::Focus::SwTo) => true,
        None => app.prompt.is_empty(),
        _ => false,
    }
}

/// Prompt owns the keyboard unless a field is focused.
/// Returns true when the app should exit.
/// Route a key event to whichever modal overlay [`App::active_overlay`]
/// reports. Exhaustive over [`tui::OverlayKind`] so a new overlay cannot be
/// added without wiring its key handling.
fn handle_overlay_key(
    ctx: &Ctx,
    app: &mut App,
    overlay: tui::OverlayKind,
    code: KeyCode,
    mods: KeyModifiers,
) -> bool {
    use tui::OverlayKind;
    match overlay {
        OverlayKind::Seed => match code {
            KeyCode::Esc => app.cancel_seed_card(),
            KeyCode::Enter => submit_seed(ctx, app),
            KeyCode::Char('c' | 'C') if app.seed_words.is_some() => copy_seed(ctx, app),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) => app.type_char(c),
            _ => {}
        },
        OverlayKind::Donate => match code {
            KeyCode::Esc => app.cancel_donate_card(),
            KeyCode::Enter => submit_donate(ctx, app),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char('c' | 'C')
                if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && app
                        .donate_card
                        .as_ref()
                        .is_some_and(|d| d.amount.is_empty()) =>
            {
                copy_donate(ctx)
            }
            KeyCode::Char(c) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                app.type_char(c)
            }
            _ => {}
        },
        OverlayKind::Request => match code {
            KeyCode::Esc => app.cancel_request_card(),
            KeyCode::Enter => submit_request(ctx, app),
            KeyCode::Up => app.step_receive(-1),
            KeyCode::Down => app.step_receive(1),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) => app.type_char(c),
            _ => {}
        },
        OverlayKind::ContactAdd => match code {
            KeyCode::Esc => app.cancel_contact_add(),
            KeyCode::Enter => submit_contact_add(ctx, app),
            KeyCode::Tab | KeyCode::Down => app.cycle_focus(),
            KeyCode::BackTab | KeyCode::Up => app.cycle_focus_back(),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                app.type_char(c)
            }
            _ => {}
        },
        OverlayKind::Contact => match code {
            KeyCode::Esc => app.cancel_contact_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.contact_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.contact_picker_move(1),
            KeyCode::Home => app.contact_picker_move(-PAGE_JUMP),
            KeyCode::End => app.contact_picker_move(PAGE_JUMP),
            KeyCode::Char('a' | 'A') => app.open_contact_add(),
            KeyCode::Enter => contact_enter(ctx, app),
            _ => {}
        },
        OverlayKind::Asset => match code {
            KeyCode::Esc => {
                if !app.asset_picker_escape() {
                    app.cancel_asset_picker();
                }
            }
            KeyCode::Up | KeyCode::Char('k') => app.asset_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.asset_picker_move(1),
            KeyCode::PageUp => app.asset_picker_move(-PAGE_JUMP),
            KeyCode::PageDown => app.asset_picker_move(PAGE_JUMP),
            KeyCode::Home => app.asset_picker_goto(0),
            KeyCode::End => app.asset_picker_goto(usize::MAX),
            KeyCode::Enter => asset_enter(ctx, app),
            KeyCode::Backspace => app.asset_picker_backspace(),
            KeyCode::Char(c) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                app.asset_picker_type(c)
            }
            _ => {}
        },
        OverlayKind::Payout => match code {
            KeyCode::Esc => app.cancel_payout_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.payout_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.payout_picker_move(1),
            KeyCode::Home => app.payout_picker_move(-PAGE_JUMP),
            KeyCode::End => app.payout_picker_move(PAGE_JUMP),
            KeyCode::Enter => payout_enter(ctx, app),
            _ => {}
        },
        OverlayKind::Fiat => match code {
            KeyCode::Esc => {
                if !app.fiat_picker_escape() {
                    app.cancel_fiat_picker();
                }
            }
            KeyCode::Up => app.fiat_picker_move(-1),
            KeyCode::Down => app.fiat_picker_move(1),
            KeyCode::PageUp => app.fiat_picker_move(-FIAT_PAGE),
            KeyCode::PageDown => app.fiat_picker_move(FIAT_PAGE),
            KeyCode::Home => app.fiat_picker_goto(0),
            KeyCode::End => app.fiat_picker_goto(usize::MAX),
            KeyCode::Enter => fiat_enter(ctx, app),
            KeyCode::Backspace => app.fiat_picker_backspace(),
            KeyCode::Char('p' | 'P') if app.fiat_command_letter('p') => pin_fiat(ctx, app),
            KeyCode::Char('s' | 'S') if app.fiat_command_letter('s') => sort_fiat(ctx, app),
            KeyCode::Char(c) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                app.fiat_picker_type(c)
            }
            _ => {}
        },
        OverlayKind::Keys => {
            if app.keys_card.is_some() {
                match code {
                    KeyCode::Esc | KeyCode::Enter => app.cancel_keys_card(),
                    KeyCode::Char('v') => {
                        if let Some(k) = app.keys_card.as_ref() {
                            let view_hex = k.view_hex.clone();
                            copy_osc52(&view_hex);
                            app.arm_clipboard_clear();
                            toast(ctx, "copied private view key (auto-clears in 30s)");
                        }
                    }
                    KeyCode::Char('b') => match backup_wallet(ctx, None) {
                        Ok(msg) => app.note(Severity::Info, msg),
                        Err(e) => app.note(Severity::Err, e),
                    },
                    KeyCode::Char('s') => {
                        if let Some(k) = app.keys_card.as_ref() {
                            if let Some(spend) = k.spend_hex.clone() {
                                copy_osc52(&spend);
                                app.arm_clipboard_clear();
                                toast(ctx, "copied private spend key (auto-clears in 30s)");
                            } else {
                                toast_err(ctx, "watch-only wallet has no spend key");
                            }
                        }
                    }
                    _ => {}
                }
            } else {
                match code {
                    KeyCode::Esc => app.cancel_keys_card(),
                    KeyCode::Enter => submit_keys(ctx, app),
                    KeyCode::Backspace => app.backspace(),
                    KeyCode::Char(c) => app.type_char(c),
                    _ => {}
                }
            }
        }
        OverlayKind::Account => match code {
            KeyCode::Esc => app.cancel_account_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.account_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.account_picker_move(1),
            KeyCode::Home => app.account_picker_move(-PAGE_JUMP),
            KeyCode::End => app.account_picker_move(PAGE_JUMP),
            KeyCode::Enter => apply_account_picker(ctx, app),
            KeyCode::Char('d' | 'D') | KeyCode::Delete => {
                if let Some(idx) = app.selected_account_picker() {
                    account_cmd(ctx, app, Some("delete".to_string()), Some(idx.to_string()));
                }
            }
            _ => {}
        },
        OverlayKind::Lang => match code {
            KeyCode::Esc => app.cancel_lang_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.lang_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.lang_picker_move(1),
            KeyCode::Home => app.lang_picker_move(-PAGE_JUMP),
            KeyCode::End => app.lang_picker_move(PAGE_JUMP),
            KeyCode::Enter => {
                if let Some(lang) = app.take_lang_picker() {
                    i18n::save_current();
                    toast(ctx, format!("language: {} ({})", lang.name(), lang.code()));
                }
            }
            _ => {}
        },
        OverlayKind::Theme => match code {
            KeyCode::Esc => app.cancel_theme_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.theme_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.theme_picker_move(1),
            KeyCode::Home => app.theme_picker_move(-PAGE_JUMP),
            KeyCode::End => app.theme_picker_move(PAGE_JUMP),
            KeyCode::Enter => keep_theme(ctx, app),
            _ => {}
        },
        OverlayKind::Fee => match code {
            KeyCode::Esc => app.cancel_fee_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.fee_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.fee_picker_move(1),
            KeyCode::Home => app.fee_picker_move(-PAGE_JUMP),
            KeyCode::End => app.fee_picker_move(PAGE_JUMP),
            KeyCode::Enter => fee_enter(ctx, app),
            _ => {}
        },
        OverlayKind::Network => match code {
            KeyCode::Esc => app.cancel_network_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.network_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.network_picker_move(1),
            KeyCode::Home => app.network_picker_move(-PAGE_JUMP),
            KeyCode::End => app.network_picker_move(PAGE_JUMP),
            KeyCode::Enter => network_enter(ctx, app),
            _ => {}
        },
    }
    false
}

fn handle_key(ctx: &Ctx, app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.contains(KeyModifiers::CONTROL) {
        // The send form's two chords. They only mean something while
        // that form has the keyboard, so no other screen changes under
        // them.
        // A sweep has no rows to add: its amount comes from the wallet,
        // so `^A` would turn the form into something it is not.
        if app.pane == Pane::Send
            && app.focus.is_some()
            && app.send_confirm.is_none()
            && !app.sweeping
        {
            match code {
                KeyCode::Char('a' | 'A') => {
                    if app.s_multi {
                        app.add_send_row();
                    } else {
                        app.open_multi_send();
                    }
                    return false;
                }
                KeyCode::Char('d' | 'D') if app.s_multi => {
                    app.del_send_row();
                    return false;
                }
                _ => {}
            }
        }
        // `^O` is the address book where an address is what the screen
        // wants next: the send form's destination and the receive pane's
        // clipboard. A chord, because the send form's fields take letters.
        if app.unlocked
            && matches!(app.pane, Pane::Send | Pane::Receive)
            && app.contact_picker.is_none()
            && app.fiat_picker.is_none()
            && app.theme_picker.is_none()
            && app.fee_picker.is_none()
            && app.network_picker.is_none()
            && app.pw_change.is_none()
            && matches!(code, KeyCode::Char('o' | 'O'))
        {
            app.open_contact_picker();
            return false;
        }
        // On the swap pane the three address actions are chords, not
        // letters: the payout field is where an address is typed, so a
        // bare `n`, `r` or `a` has to reach the buffer.
        if app.unlocked
            && app.pane == Pane::Swap
            && app.fiat_picker.is_none()
            && app.theme_picker.is_none()
            && app.fee_picker.is_none()
            && app.network_picker.is_none()
        {
            match code {
                KeyCode::Char('n' | 'N') => {
                    if app.swap.to.eq_ignore_ascii_case("xmr") {
                        issue_subaddress(ctx, app, true);
                    } else {
                        toast_err(
                            ctx,
                            format!(
                                "a subaddress pays XMR — receive to is {}",
                                app.swap.to.to_uppercase()
                            ),
                        );
                    }
                    return false;
                }
                KeyCode::Char('r' | 'R') => {
                    name_subaddress_prompt(ctx, app);
                    return false;
                }
                KeyCode::Char('a' | 'A') => {
                    let msg = app.toggle_payout_addr();
                    toast(ctx, msg);
                    return false;
                }
                _ => {}
            }
        }
        // `^L` locks rather than redraws: the terminal repaints on its
        // own, and the key is the fastest way to put the keys away. `^W`
        // closes back to the wallet list instead of asking for the same
        // file's password.
        if matches!(code, KeyCode::Char('l' | 'L')) {
            lock_wallet(ctx, app);
            return false;
        }
        if matches!(code, KeyCode::Char('w' | 'W')) {
            close_wallet(ctx, app);
            return false;
        }
        // The fiat list's two chords belong to the list, not the app: the
        // generic control handler below would return before the picker
        // ever saw them, leaving the hint's `^s`/`^p` dead.
        if app.fiat_picker.is_some() {
            match code {
                KeyCode::Char('p' | 'P') => {
                    pin_fiat(ctx, app);
                    return false;
                }
                KeyCode::Char('s' | 'S') => {
                    sort_fiat(ctx, app);
                    return false;
                }
                _ => {}
            }
        }
        // Ctrl+V reads the clipboard in-process. A terminal's own paste
        // key goes through the multiplexer first (herdr, tmux, screen),
        // and when that layer drops the bracketed-paste markers the seed
        // arrives as a burst of keystrokes instead of one paste.
        // On the donation card `c` is an amount character (`10 cad`), so
        // copying the fixed address moves to the conventional chord.
        if app.donate_card.is_some() && matches!(code, KeyCode::Char('c' | 'C')) {
            copy_donate(ctx);
            return false;
        }
        return match code {
            KeyCode::Char('v' | 'V') => {
                paste_clipboard(ctx, app);
                false
            }
            _ => code == KeyCode::Char('c'),
        };
    }
    // The seed gate takes the whole keyboard: Enter acknowledges, and
    // nothing may navigate away from an unbacked-up seed.
    if app.pending_backup.is_some() {
        match code {
            KeyCode::Enter => {
                app.pending_backup = None;
                app.backup_passphrase = false;
            }
            KeyCode::Char('c' | 'C') => {
                if let Some(words) = app.pending_backup.clone() {
                    copy_words(ctx, app, &words);
                }
            }
            _ => {}
        }
        return false;
    }
    // Naming an address is typing, not commanding: the buffer is the
    // label, so no shortcut may fire and Enter is the save. esc leaves
    // the stored name untouched.
    if app.naming.is_some() || app.out_naming.is_some() {
        match code {
            KeyCode::Esc => {
                app.cancel_name();
                app.cancel_output_name();
            }
            KeyCode::Enter => commit_name(ctx, app),
            KeyCode::Backspace => {
                app.prompt.pop();
                app.menu_sel = 0;
            }
            KeyCode::Char(c) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                app.prompt.push(c);
                app.menu_sel = 0;
            }
            _ => {}
        }
        return false;
    }
    // `/local` → `o`: the node's config file. A modal because every key is
    // either a row to walk or a character of the value being typed — `q`
    // must not quit while an address is half-entered.
    if app.node_opts.is_some() {
        let editing = app.node_opts.as_ref().is_some_and(|o| o.edit.is_some());
        match code {
            KeyCode::Esc => {
                if editing {
                    app.opts_cancel_edit();
                } else {
                    app.close_node_opts();
                }
            }
            KeyCode::Enter => {
                if editing {
                    app.opts_commit();
                } else {
                    app.opts_start_edit();
                }
            }
            KeyCode::Up | KeyCode::Char('k') if !editing => app.opts_move(-1),
            KeyCode::Down | KeyCode::Char('j') if !editing => app.opts_move(1),
            KeyCode::Home if !editing => app.opts_move(-(i32::MAX / 2)),
            KeyCode::End if !editing => app.opts_move(i32::MAX / 2),
            KeyCode::Backspace if editing => app.opts_backspace(),
            KeyCode::Char(c)
                if editing && !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                app.opts_type(c)
            }
            _ => {}
        }
        return false;
    }
    // The Add node card is modal too: its fields are editing buffers, so
    // no shortcut may fire while it is open.
    if app.add_node.is_some() {
        match code {
            KeyCode::Esc => app.cancel_add_node(),
            KeyCode::Enter => submit_add_node(ctx, app),
            KeyCode::Tab => app.cycle_focus(),
            KeyCode::BackTab => app.cycle_focus_back(),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                app.type_char(c)
            }
            _ => {}
        }
        return false;
    }
    // The password card is a modal too, and stricter than the rest: the
    // buffer holds the file password, so no shortcut may fire while it
    // is open. Enter is the only key that writes.
    if app.pw_change.is_some() {
        match code {
            KeyCode::Esc => app.cancel_password_change(),
            KeyCode::Enter => submit_password_change(ctx, app),
            KeyCode::Tab => app.cycle_focus(),
            KeyCode::BackTab => app.cycle_focus_back(),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) => app.type_char(c),
            _ => {}
        }
        return false;
    }
    if app.delete_account_card.is_some() {
        match code {
            KeyCode::Esc => app.cancel_delete_account_card(),
            KeyCode::Enter => submit_delete_account(ctx, app),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) => app.type_char(c),
            _ => {}
        }
        return false;
    }
    // Deleting or renaming a wallet file asks for its password first, so
    // the card is modal until the password is typed or esc drops it.
    if app.wallet_file_card.is_some() {
        match code {
            KeyCode::Esc => app.cancel_wallet_file_card(),
            KeyCode::Enter => submit_wallet_file(app),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) => app.type_char(c),
            _ => {}
        }
        return false;
    }
    if let Some(overlay) = app.active_overlay() {
        return handle_overlay_key(ctx, app, overlay, code, mods);
    }
    match code {
        KeyCode::Esc => {
            if app.pane == Pane::Swap && app.swap.history_open {
                app.swap.history_open = false;
            } else if app.pane == Pane::Swap
                && app.swap.trade.is_some()
                && app.focus.is_none()
                && app.prompt.is_empty()
                && !app.show_help
            {
                clear_swap_trade(ctx, app);
            } else if !app.close() {
                close_wallet(ctx, app);
            }
            false
        }
        // `?` is not a second door. It opens the same palette `/` does.
        KeyCode::Char('?') if idle(app) => {
            app.prompt = "/".to_string();
            app.menu_sel = 0;
            false
        }
        // `q` quits cleanly (saving first) when nothing is being typed into
        // and the debug console is not waiting for a plain command.
        KeyCode::Char('q')
            if idle(app) && !mods.intersects(KeyModifiers::ALT) && app.pane != Pane::Debug =>
        {
            true
        }
        // `w` closes the wallet to the wallet list, the same as `^W`.
        // The debug console keeps its letters for its own commands.
        KeyCode::Char('w') if app.unlocked && idle(app) && app.pane != Pane::Debug => {
            close_wallet(ctx, app);
            false
        }
        // `o` is the detail view's way out to a block explorer, and only
        // there: on a form it is a letter in an address.
        KeyCode::Char('o') if idle(app) && app.pane == Pane::Balance && app.show_tx => {
            open_explorer(ctx, app);
            false
        }
        // `p` copies the proof a recipient can check, in the order
        // `check_tx_key` takes it: txid, key, address.
        KeyCode::Char('p') if idle(app) && app.pane == Pane::Balance && app.show_tx => {
            copy_tx_proof(ctx, app);
            false
        }
        // The swap card advertises `c copy address` while its fields keep
        // the keyboard, so `c` cannot wait for `idle`. Paying the deposit
        // is the whole point of the card; the one place the letter must
        // still type is the payout address, where `c` is part of an
        // address rather than an action.
        KeyCode::Char('c')
            if app.pane == Pane::Swap
                && app.swap.trade.is_some()
                && app.prompt.is_empty()
                && app.naming.is_none()
                && app.out_naming.is_none()
                && app.focus != Some(tui::Focus::SwPayout) =>
        {
            copy_key(ctx, app);
            false
        }
        // `r` re-quotes on the swap form when the amount is still a plain
        // number; once fiat words are being typed (`50 eur`) the letter
        // belongs to the field. A pointer field keeps its letters too. A
        // live trade is left alone: its deposit address is the one thing
        // a new quote would throw away, and Enter already refreshes its
        // status.
        KeyCode::Char('r')
            if app.unlocked
                && app.pane == Pane::Swap
                && !swap_trade_live(app)
                && (idle(app)
                    || (app.focus == Some(tui::Focus::SwAmount)
                        && !app.swap.amount.is_empty()
                        && app
                            .swap
                            .amount
                            .chars()
                            .all(|c| c.is_ascii_digit() || c == '.')))
                && app.prompt.is_empty()
                && app.asset_picker.is_none()
                && app.payout_picker.is_none() =>
        {
            swap_quote(ctx, app);
            false
        }
        // `g` switches which service new quotes are asked of. Allowed
        // whenever not typing a payout address or fiat letters in the
        // amount field (`50 gbp`), so pressing `g` on `/swap` works
        // without having to press Esc first. A live trade keeps the rail
        // that made it either way.
        KeyCode::Char('g')
            if app.unlocked
                && app.pane == Pane::Swap
                && !app.swap.history_open
                && !swap_trade_live(app)
                && app.prompt.is_empty()
                && app.naming.is_none()
                && app.out_naming.is_none()
                && !app.menu_open()
                && app.asset_picker.is_none()
                && app.payout_picker.is_none()
                && app.focus != Some(tui::Focus::SwPayout)
                && (app.focus != Some(tui::Focus::SwAmount)
                    || app
                        .swap
                        .amount
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '.')) =>
        {
            toggle_swap_rail(ctx, app);
            false
        }
        // `f` on the swap pane toggles Floating vs Fixed rate.
        KeyCode::Char('f')
            if app.unlocked
                && app.pane == Pane::Swap
                && !app.swap.history_open
                && !swap_trade_live(app)
                && app.prompt.is_empty()
                && app.naming.is_none()
                && app.out_naming.is_none()
                && !app.menu_open()
                && app.asset_picker.is_none()
                && app.payout_picker.is_none()
                && app.focus != Some(tui::Focus::SwPayout)
                && (app.focus != Some(tui::Focus::SwAmount)
                    || app
                        .swap
                        .amount
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '.')) =>
        {
            toggle_swap_rate_mode(ctx, app);
            false
        }
        // `h` on the swap pane toggles the encrypted swap history view.
        KeyCode::Char('h')
            if app.unlocked
                && app.pane == Pane::Swap
                && app.prompt.is_empty()
                && app.naming.is_none()
                && app.out_naming.is_none()
                && !app.menu_open()
                && app.asset_picker.is_none()
                && app.payout_picker.is_none()
                && app.focus != Some(tui::Focus::SwPayout)
                && (app.focus != Some(tui::Focus::SwAmount)
                    || app
                        .swap
                        .amount
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '.')) =>
        {
            app.swap.history_open = !app.swap.history_open;
            if app.swap.history_open {
                app.focus = None;
                app.swap.history_sel = app
                    .swap
                    .history_sel
                    .min(app.swap.history.len().saturating_sub(1));
            }
            false
        }
        // Navigation inside the swap history view.
        KeyCode::Up | KeyCode::Char('k')
            if app.unlocked && app.pane == Pane::Swap && app.swap.history_open =>
        {
            app.swap.history_sel = app.swap.history_sel.saturating_sub(1);
            false
        }
        KeyCode::Down | KeyCode::Char('j')
            if app.unlocked && app.pane == Pane::Swap && app.swap.history_open =>
        {
            if !app.swap.history.is_empty() {
                app.swap.history_sel =
                    (app.swap.history_sel + 1).min(app.swap.history.len().saturating_sub(1));
            }
            false
        }
        KeyCode::Enter if app.unlocked && app.pane == Pane::Swap && app.swap.history_open => {
            if let Some(order) = app.swap.history.get(app.swap.history_sel).cloned() {
                let trade = order.to_trade();
                if let Ok(mut sh) = ctx.shared.lock() {
                    sh.swap_trade = Some(trade);
                    sh.swap_msg.clear();
                }
                app.swap.history_open = false;
                app.focus = None;
                swap_refresh(ctx);
            }
            false
        }
        KeyCode::Char('d') | KeyCode::Backspace
            if app.unlocked && app.pane == Pane::Swap && app.swap.history_open =>
        {
            if let Some(order) = app.swap.history.get(app.swap.history_sel).cloned() {
                let rail = order.rail;
                let id = order.trade_id.clone();
                swap::remove_saved_order_from(&mut app.swap.history, rail, &id);
                app.swap.history_sel = app
                    .swap
                    .history_sel
                    .min(app.swap.history.len().saturating_sub(1));
                let wallet_arc = ctx
                    .shared
                    .lock()
                    .ok()
                    .and_then(|sh| sh.wallet.clone());
                let shared = ctx.shared.clone();
                let id_for_task = id.clone();
                ctx.rt.spawn(async move {
                    if let Some(w_arc) = wallet_arc {
                        let mut w = w_arc.lock().await;
                        if swap::remove_saved_order_from(&mut w.swap_history, rail, &id_for_task) {
                            let updated = w.swap_history.clone();
                            let _ = wallet::save(&w);
                            if let Ok(mut s) = shared.lock() {
                                s.swap_history = updated;
                            }
                        }
                    }
                });
                toast(ctx, format!("removed swap {id} from history"));
            }
            false
        }
        // One key each for the three things the shelf is for. The
        // highlighted file is already the subject, so none of them asks
        // for a name to be typed first.
        KeyCode::Char('c') if welcome_idle(app) => {
            open_unlock_form(app, tui::UnlockMode::Create);
            false
        }
        KeyCode::Char('r') if welcome_idle(app) => {
            rename_shelf_wallet(app);
            false
        }
        KeyCode::Char('d') if welcome_idle(app) => {
            delete_shelf_wallet(app);
            false
        }
        // On the debug console `c` starts `clear`, so the copy shortcut
        // stays off that screen.
        KeyCode::Char('c') if idle(app) && app.pane != Pane::Debug => {
            copy_key(ctx, app);
            false
        }
        // `n` is the receive pane's one action: hand out the next
        // subaddress, so two payers are not told the same address.
        KeyCode::Char('n') if idle(app) && app.pane == Pane::Receive => {
            issue_subaddress(ctx, app, false);
            false
        }
        // `r` in the Node pane re-tests every listed node. It works
        // locked too: finding a fast node is a reason to open the picker
        // before a wallet exists.
        KeyCode::Char('r')
            if idle(app)
                && (app.lock_pane == Some(Pane::Node)
                    || (app.unlocked && app.pane == Pane::Node)) =>
        {
            nodes_test(ctx, app);
            false
        }
        // `n` in the Node pane filters the list to one network. It works
        // locked too, like `r`: the network a pick would move to is the
        // reason the picker is open.
        KeyCode::Char('n')
            if idle(app)
                && (app.lock_pane == Some(Pane::Node)
                    || (app.unlocked && app.pane == Pane::Node)) =>
        {
            app.cycle_node_net();
            false
        }
        // `a` in the Node pane opens the Add node card: a custom host and
        // optional login, never credentials typed into the URL field.
        KeyCode::Char('a')
            if idle(app)
                && !app.show_help
                && (app.lock_pane == Some(Pane::Node)
                    || (app.unlocked && app.pane == Pane::Node)) =>
        {
            app.open_add_node();
            false
        }
        // `r` names the address on screen, the same as the shelf's rename
        // key. Only on the receive pane: elsewhere `r` is a letter.
        // `/local` has two keys of its own: `o` for the node's settings and
        // `x` to stop the child. Stopping is explicit on purpose — no other
        // action (a connect, a lock, leaving the pane) may end a sync.
        KeyCode::Char('o') if idle(app) && app.pane == Pane::Local => {
            app.open_node_opts();
            false
        }
        KeyCode::Char('x') if idle(app) && app.pane == Pane::Local => {
            local_stop(ctx);
            false
        }
        // `s` on `/local` installs the node as a systemd user service; once
        // it is installed the same key reports it instead of rewriting it.
        KeyCode::Char('s') if idle(app) && app.pane == Pane::Local => {
            let network = app.network_name().to_string();
            let action = if local::service_installed(&network) {
                None
            } else {
                Some("install".to_string())
            };
            run_service(ctx, network, action);
            false
        }
        // `b` on `/local` starts (or stops) a mainnet P2P node bootstrap send.
        KeyCode::Char('b') if idle(app) && app.pane == Pane::Local => {
            let active = ctx
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .bootstrap_stop
                .is_some();
            let action = if active {
                Some("stop".to_string())
            } else {
                Some("send".to_string())
            };
            run_bootstrap(ctx, app, action, None);
            false
        }
        KeyCode::Char('r') if idle(app) && app.pane == Pane::Receive => {
            name_subaddress_prompt(ctx, app);
            false
        }
        // `a` asks for an amount on the receive pane: a card with the
        // number, the address, and the QR it would produce.
        KeyCode::Char('a') if idle(app) && app.pane == Pane::Receive => {
            app.open_request_card(None);
            false
        }
        // On the coin list `f` and `s` are the two actions the pane is
        // for, so they act on the highlighted output instead of toggling
        // fiat or stealth. Every other screen keeps those two toggles.
        KeyCode::Char('f') if idle(app) && app.pane == Pane::Outputs => {
            freeze_output(ctx, app);
            false
        }
        KeyCode::Char('s') if idle(app) && app.pane == Pane::Outputs => {
            pick_output(ctx, app);
            false
        }
        KeyCode::Char('r') if idle(app) && app.pane == Pane::Outputs => {
            rename_output(ctx, app);
            false
        }
        // The two display toggles get a key each. They change what the
        // screen shows and nothing about the wallet, so they work from any
        // pane and while locked — a price in the title is as revealing as
        // a balance when the screen is being shared.
        KeyCode::Char('f') if idle(app) => {
            toggle_fiat(ctx, app);
            false
        }
        KeyCode::Char('s') if idle(app) => {
            let msg = app.toggle_stealth();
            toast(ctx, msg);
            false
        }
        // A taken name does not advance: leaving the field is where the
        // form learns the rest of it cannot be submitted.
        KeyCode::Tab => {
            if app.unlock_name_taken() {
                say_name_taken(app);
            } else if can_cycle_pane(app) && app.fields().is_empty() {
                app.cycle_pane(1);
            } else {
                app.cycle_focus();
            }
            false
        }
        KeyCode::BackTab => {
            if app.unlock_name_taken() {
                say_name_taken(app);
            } else if can_cycle_pane(app) && app.fields().is_empty() {
                app.cycle_pane(-1);
            } else {
                app.cycle_focus_back();
            }
            false
        }
        KeyCode::Left if can_cycle_pane(app) => {
            app.cycle_pane(-1);
            false
        }
        KeyCode::Right if can_cycle_pane(app) => {
            app.cycle_pane(1);
            false
        }
        KeyCode::Backspace => {
            if app.focus.is_some() {
                app.backspace();
            } else {
                app.prompt.pop();
                app.menu_sel = 0;
            }
            false
        }
        KeyCode::Up => {
            app.nav(-1);
            false
        }
        KeyCode::Down => {
            app.nav(1);
            false
        }
        KeyCode::PageUp => {
            app.page(-1);
            false
        }
        KeyCode::PageDown => {
            app.page(1);
            false
        }
        KeyCode::Home => {
            app.nav(-PAGE_JUMP);
            false
        }
        KeyCode::End => {
            app.nav(PAGE_JUMP);
            false
        }
        KeyCode::Enter => action_enter(ctx, app),
        KeyCode::Char(c) => {
            // A digit on the swap form is the amount, whatever the cursor
            // was on: the pair and receive-to are picked from lists, so
            // there is nothing else a number typed there could mean.
            if swap_amount_digit(app, c) {
                app.focus = Some(tui::Focus::SwAmount);
                app.type_char(c);
            // A `/` typed into an empty field opens the command palette
            // from any form (unlock, send, swap, node). A field with text
            // in it keeps the character: passwords, `account/minor` specs,
            // and daemon URLs may all contain slashes.
            } else if c == '/' && app.prompt.is_empty() && app.field_empty() {
                app.focus = None;
                app.prompt.push(c);
                app.menu_sel = 0;
            } else if app.focus.is_some() {
                app.type_char(c);
            } else if app.unlocked && app.prompt.is_empty() && c == '`' {
                app.debug_drawer = !app.debug_drawer;
            } else if app.unlocked
                && app.pane == Pane::Miner
                && app.focus.is_none()
                && app.prompt.is_empty()
                && c == 'p'
            {
                let next = match app.miner_pool.as_deref() {
                    None => Some(tui::POPULAR_POOLS[0].1.to_string()),
                    Some(cur) => {
                        let idx = tui::POPULAR_POOLS.iter().position(|(_, a)| *a == cur);
                        match idx {
                            Some(i) if i + 1 < tui::POPULAR_POOLS.len() => {
                                Some(tui::POPULAR_POOLS[i + 1].1.to_string())
                            }
                            _ => None,
                        }
                    }
                };
                app.miner_pool = next.clone();
                ctx.shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .miner_pool = next.clone();
                let msg = match next.as_deref() {
                    None => "miner mode: solo (daemon)".to_string(),
                    Some(addr) => {
                        let name = tui::POPULAR_POOLS
                            .iter()
                            .find(|(_, a)| *a == addr)
                            .map(|(n, _)| *n)
                            .unwrap_or(addr);
                        format!("miner pool: {name} ({addr})")
                    }
                };
                toast(ctx, &msg);
            } else if app.unlocked && app.prompt.is_empty() && matches!(c, '1'..='8') {
                let target = match c {
                    '1' => Pane::Balance,
                    '2' => Pane::Send,
                    '3' => Pane::Receive,
                    '4' => Pane::Swap,
                    '5' => Pane::Outputs,
                    '6' => Pane::Node,
                    '7' => Pane::Local,
                    '8' => Pane::Miner,
                    _ => unreachable!(),
                };
                app.set_pane(target);
            } else {
                app.prompt.push(c);
                app.menu_sel = 0;
            }
            false
        }
        _ => false,
    }
}

/// Pointer events, resolved against the regions the last frame drew.
///
/// A click is translated into the same state changes the keyboard makes
/// — highlight a row, then act — rather than a second implementation of
/// each action. That is what keeps the two input paths honest: if a
/// click can send, so can Enter, and neither can do something the other
/// cannot. Nothing here can quit the app: a mis-click must never be the
/// last thing that happens.
fn handle_mouse(ctx: &Ctx, app: &mut App, m: MouseEvent) {
    use crossterm::event::{MouseButton, MouseEventKind};
    match m.kind {
        MouseEventKind::ScrollUp => app.wheel(true),
        MouseEventKind::ScrollDown => app.wheel(false),
        MouseEventKind::Down(MouseButton::Left) => match app.click(m.column, m.row) {
            // A row in the open palette runs its command, exactly as if
            // it had been highlighted and Enter pressed.
            Some(Click::Menu) => {
                action_enter(ctx, app);
            }
            Some(Click::Account(i)) => {
                app.account_picker_goto(i);
                apply_account_picker(ctx, app);
            }
            Some(Click::Lang(i)) => {
                app.lang_picker_goto(i);
                if let Some(lang) = app.take_lang_picker() {
                    i18n::save_current();
                    toast(ctx, format!("language: {} ({})", lang.name(), lang.code()));
                }
            }
            Some(Click::Theme(i)) => {
                app.theme_picker_goto(i);
                keep_theme(ctx, app);
            }
            Some(Click::Fee(i)) => {
                app.fee_picker_goto(i);
                fee_enter(ctx, app);
            }
            Some(Click::Network(i)) => {
                app.network_picker_goto(i);
                network_enter(ctx, app);
            }
            // A currency row is the whole action: there is nothing to
            // preview, so a click that only moved the highlight would
            // need a second click to do anything.
            Some(Click::Fiat(_)) => fiat_enter(ctx, app),
            // A row in either swap list is the whole action, as Enter is:
            // the choice is taken, not just highlighted.
            Some(Click::Asset) => asset_enter(ctx, app),
            Some(Click::Payout) => payout_enter(ctx, app),
            Some(Click::FiatPin) => pin_fiat(ctx, app),
            Some(Click::FiatSort) => sort_fiat(ctx, app),
            // Picking a node dials it — the list is only there to be
            // chosen from, so a click that only moved the highlight
            // would need a second click to do anything.
            Some(Click::Node) => {
                node_enter(ctx, app);
            }
            // The lock screen's node row and the form's: both open the
            // list the same way `/nodes` does.
            Some(Click::NodeList) => open_node_list(app),
            None => {}
        },
        // Right-click is the back key: it closes the detail view, the
        // palette, or a pane, and never sends anything.
        MouseEventKind::Down(MouseButton::Right) => {
            app.close();
        }
        _ => {}
    }
}

/// Big enough to slam a selection to either end of any list.
const PAGE_JUMP: i32 = 1_000_000;
/// A screenful of the fiat list. The picker scrolls by where the highlight
/// goes, so a page only has to be about what fits in a terminal card.
const FIAT_PAGE: i32 = 10;

/// Split `$BROWSER` into candidate executable paths without shell expansion.
/// On Unix `$BROWSER` is a `:`-separated list (RFC / Freedesktop convention),
/// so splitting on `:` preserves spaces inside executable paths.
fn parse_browser_env(raw: &str) -> Vec<String> {
    #[cfg(unix)]
    let entries = raw.split(':');
    #[cfg(not(unix))]
    let entries = std::iter::once(raw);
    entries
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// `o` in the transaction detail: hand the transaction to the system
/// browser. `$BROWSER` first because it is the user's stated preference,
/// then the launcher a Linux desktop and macOS each have.
///
/// The link is a convenience, never the only way to the information: the
/// hash is on screen and `c` copies it, so a machine with no browser is
/// not a machine that cannot check a transaction.
fn open_explorer(ctx: &Ctx, app: &App) {
    if app.tor == tor::Mode::Only || tor::mode() == tor::Mode::Only {
        toast_err(
            ctx,
            "tor only mode — refusing external browser launch (c copies the hash)",
        );
        return;
    }
    let Some(h) = app.selected_tx() else {
        toast_err(ctx, "no transaction selected");
        return;
    };
    let Some(url) = tui::explorer_url(app.network_idx, &h.tx_hash) else {
        toast_err(ctx, "no explorer for this network — c copies the hash");
        return;
    };
    let mut launchers: Vec<String> = Vec::new();
    if let Ok(b) = std::env::var("BROWSER") {
        launchers.extend(parse_browser_env(&b));
    }
    launchers.push("termux-open-url".to_string());
    launchers.push("xdg-open".to_string());
    launchers.push("open".to_string());
    let mut launched = false;
    for bin in launchers {
        let Ok(mut child) = std::process::Command::new(&bin)
            .arg(&url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            continue;
        };
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        launched = true;
        break;
    }
    if launched {
        toast(ctx, "opened the explorer in the browser");
    } else {
        toast_err(
            ctx,
            "no browser launcher — c copies the hash for xmrchain.net",
        );
    }
}

/// `p` in the transaction detail: the sender's proof. A single-recipient
/// send carries its destination in the label, so the triple can be copied
/// whole; a batch can only supply the txid and key, one address per line
/// belongs to the person sending it.
fn copy_tx_proof(ctx: &Ctx, app: &mut App) {
    let Some(h) = app.selected_tx() else {
        toast_err(ctx, "no transaction selected");
        return;
    };
    let Some(key) = h.tx_key.as_deref() else {
        toast_err(ctx, "no tx key — only a send this wallet built has one");
        return;
    };
    let net = nodes::network_of(app.network_idx);
    let dest = h
        .label
        .strip_prefix("sent to ")
        .map(str::trim)
        .filter(|addr| wallet::addr_valid(net, addr));
    let payload = match dest {
        Some(addr) => format!("{} {key} {addr}", h.tx_hash),
        None => format!("{} {key}", h.tx_hash),
    };
    let msg = match dest {
        Some(_) => "copied txid, tx key and address (auto-clears in 30s) — check it with /check",
        None => "copied txid and key (auto-clears in 30s) — add the recipient's address on each proof line",
    };
    copy_osc52(&payload);
    app.arm_clipboard_clear();
    toast(ctx, msg);
}

/// `/check <txid> <tx key> <address>`: verify a proof without the sender's
/// wallet. The chain has to answer, so this runs off the UI thread; the
/// answer is a normal notice, because the check has no state to keep.
fn check_tx_proof(ctx: &Ctx, app: &mut App, txid: String, tx_key: String, address: String) {
    let (daemon, daemon_url, network) = {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        (sh.daemon.clone(), sh.daemon_url.clone(), sh.network)
    };
    let Some(daemon) = daemon else {
        app.note(
            Severity::Err,
            "connect a node first — checking a tx key asks the chain",
        );
        return;
    };
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let result =
            wallet::check_tx_key(&daemon, &daemon_url, &txid, &tx_key, &address, network).await;
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        match result {
            Ok(check) => {
                let when = match check.height {
                    Some(h) if check.confirmations == 1 => {
                        format!("block {h}, 1 confirmation")
                    }
                    Some(h) => format!("block {h}, {} confirmations", check.confirmations),
                    None => "still in the mempool".to_string(),
                };
                sh.say(
                    Severity::Ok,
                    format!(
                        "proof: {} XMR to that address · {when}",
                        wallet::format_xmr_short(check.amount)
                    ),
                );
            }
            Err(e) => sh.say(Severity::Err, format!("proof: {e}")),
        }
    });
}

/// `c` copies whatever the current surface is actually showing: the tx
/// hash in the activity detail, a swap deposit address, else the wallet
/// address. Guessing wrong here is worse than doing nothing, so an empty
/// surface says so instead of copying something else.
fn copy_key(ctx: &Ctx, app: &App) {
    if !app.unlocked {
        toast_err(ctx, "no address yet — unlock first");
        return;
    }
    let text = if app.pane == Pane::Balance && app.show_tx {
        // A send this wallet built has its bytes on file, which is what a
        // wallet is expected to hand over; a payment that arrived has
        // only the hash, because the raw transaction never came here.
        app.selected_tx()
            .map(|h| h.raw.clone().unwrap_or_else(|| h.tx_hash.clone()))
    } else if app.pane == Pane::Swap {
        app.swap.trade.as_ref().map(|t| t.deposit_addr.clone())
    } else if app.pane == Pane::Receive {
        // The address on the receive pane, which is a subaddress once one
        // has been handed out: copying the main address instead would pay
        // the wrong place. With an amount asked for, the same copy is the
        // payment link the QR encodes — the number is the point of it.
        if app.recv_amount.is_some_and(|p| p > 0) {
            app.receive_request()
        } else {
            Some(app.shown_address())
        }
    } else if app.pane == Pane::Outputs {
        // A coin row is an amount and a block, not an address to paste:
        // copying the main address here would be a different thing from
        // what the screen shows.
        None
    } else {
        Some(app.view.address.clone())
    };
    match text {
        Some(t) if !t.is_empty() => {
            copy_osc52(&t);
            // Repeat both ends of an address after a copy: a clipboard
            // that quietly swapped it still has to match what is on
            // screen, and this is the line that catches the swap.
            // A payment link is fingerprinted on its address, not on the
            // whole URI: the ends of `monero:…?tx_amount=` say nothing
            // about whether the right address went to the clipboard.
            if let Some(rest) = t.strip_prefix("monero:") {
                let addr = rest.split('?').next().unwrap_or(rest);
                match address_fingerprint(addr) {
                    Some(fp) => toast(ctx, format!("copied link · {fp}")),
                    None => toast(ctx, "copied payment link (OSC52)"),
                }
            } else {
                match address_fingerprint(&t) {
                    Some(fp) => toast(ctx, format!("copied · {fp}")),
                    None => toast(ctx, "copied (OSC52)"),
                }
            }
        }
        _ => toast_err(ctx, "nothing to copy here"),
    }
}

/// `^C` on the donation card: the project's address, not the wallet's,
/// with the same fingerprint the copy toast shows everywhere else.
fn copy_donate(ctx: &Ctx) {
    copy_osc52(tui::DONATE_ADDRESS);
    match address_fingerprint(tui::DONATE_ADDRESS) {
        Some(fp) => toast(ctx, format!("copied donation address · {fp}")),
        None => toast(ctx, "copied donation address (OSC52)"),
    }
}

/// `/donate` Enter: hand the tip to the normal send review. The card
/// chooses the destination and the amount; nothing is built here, and the
/// review's Enter is still what signs and broadcasts, so a tip is quoted
/// before it is paid.
fn submit_donate(ctx: &Ctx, app: &mut App) {
    let Some(card) = &app.donate_card else {
        return;
    };
    if !app.unlocked {
        toast_err(ctx, "unlock a wallet first — a tip is paid from it");
        return;
    }
    let text = card.amount.trim().to_string();
    let quote = app.send_quote_for(&text).cloned();
    if let Some(ccy) = price::detect_currency(&text) {
        if quote
            .as_ref()
            .is_none_or(|p| !p.currency.eq_ignore_ascii_case(ccy))
        {
            app.note(
                Severity::Info,
                format!(
                    "fetching XMR/{} price — try again in a moment",
                    ccy.to_uppercase()
                ),
            );
            return;
        }
    }
    match App::parse_send_amount(&text, quote.as_ref()) {
        Ok(p) if p > 0 => {}
        _ => {
            toast_err(ctx, "a tip needs an amount in XMR or fiat");
            return;
        }
    }
    app.cancel_donate_card();
    app.set_pane(Pane::Send);
    app.s_addr = tui::DONATE_ADDRESS.to_string();
    app.s_amount = text;
    app.s_from.clear();
    app.sweeping = false;
    app.sweep_below = None;
    app.sweep_tx = None;
    send_review(ctx, app);
}

/// Resolve the prompt the same way everywhere: explicit args win,
/// otherwise the highlighted `/` menu match runs.
fn resolve_prompt(app: &App) -> Option<cmd::Parsed> {
    let p = app.prompt.trim();
    if !p.starts_with('/') {
        return None;
    }
    // An exact command wins, so /exit and /quit work even when the
    // palette row is named differently. The highlight is for prefixes.
    if p.contains(' ') || cmd::parse(p).is_some() {
        return cmd::parse(p);
    }
    let matches = app.menu_matches();
    matches
        .get(app.menu_sel.min(matches.len().saturating_sub(1)))
        .and_then(|m| cmd::parse(&format!("/{}", m.name)))
}

fn action_enter(ctx: &Ctx, app: &mut App) -> bool {
    // A typed command always wins: the palette is global, so `/quit`
    // works from inside the send form.
    if app.prompt.starts_with('/') {
        let Some(c) = resolve_prompt(app) else {
            toast_err(ctx, "unknown command");
            app.prompt.clear();
            app.menu_sel = 0;
            return false;
        };
        return if app.unlocked {
            run_command(ctx, app, c)
        } else {
            run_command_locked(ctx, app, c)
        };
    }
    if app.pane == Pane::Debug {
        debug_line(app);
        return false;
    }
    // Enter on the welcome screen either submits the unlock form that is
    // already up, or opens the wallet under the highlight. With neither,
    // it does nothing: there is nothing to submit.
    if !app.unlocked {
        if app.lock_pane == Some(Pane::Node) {
            return node_enter(ctx, app);
        }
        if app.form_open && app.prompt.trim().is_empty() {
            do_unlock(ctx, app);
        } else if !app.form_open && app.pick_wallet() {
            // Enter on the welcome list asks for the password, not the
            // name: the wallet was picked by pointing at it.
            app.clear_note();
        }
        return false;
    }
    match app.pane {
        Pane::Send => {
            if app.send_confirm.is_none() {
                send_review(ctx, app);
            } else {
                send_broadcast(ctx, app);
            }
        }
        Pane::Receive => copy_key(ctx, app),
        // Enter on the pair or on receive-to opens the list for that
        // field: the form is a set of choices, and only the amount is
        // typed. Anywhere else Enter still quotes, then creates — and the
        // amount is the form's last line, so the Enter that fetches the
        // quote is also where a Tab walk ends.
        Pane::Swap if app.asset_picker.is_none() && app.payout_picker.is_none() => {
            match app.focus {
                Some(tui::Focus::SwFrom) => {
                    swap_load_assets(ctx, app);
                    app.open_asset_picker(tui::SwapSide::Sell)
                }
                Some(tui::Focus::SwTo) => {
                    swap_load_assets(ctx, app);
                    app.open_asset_picker(tui::SwapSide::Buy)
                }
                Some(tui::Focus::SwPayout) if app.swap.to.eq_ignore_ascii_case("xmr") => {
                    app.open_payout_picker()
                }
                _ => swap_enter(ctx, app),
            }
        }
        Pane::Swap => swap_enter(ctx, app),
        Pane::Node => {
            node_enter(ctx, app);
        }
        Pane::Local => {
            local_enter(ctx, app);
        }
        Pane::Miner => {
            miner_toggle(ctx, app);
        }
        // Enter picks the highlighted coin, the same action `s` takes:
        // the two keys a list normally answers to should agree.
        Pane::Outputs => pick_output(ctx, app),
        Pane::Debug => debug_line(app),
        Pane::Balance => {
            if app.prompt.trim().is_empty() {
                if app.view.history.is_empty() {
                    toast_err(ctx, "no transactions yet");
                } else {
                    app.show_tx = !app.show_tx;
                }
            } else {
                app.note(Severity::Err, "type / for commands");
            }
        }
    }
    false
}

fn open_debug(app: &mut App, clear: bool) {
    if clear {
        app.clear_log();
    }
    app.set_pane(Pane::Debug);
}

fn debug_line(app: &mut App) {
    match app.prompt.trim() {
        "" | "status" => {}
        "clear" => {
            app.clear_log();
            app.flash(Severity::Info, "");
        }
        _ => app.note(Severity::Err, "unknown — status, clear, or /command"),
    }
    app.prompt.clear();
}

/// The menu index as the word `/network` takes.
fn net_name(idx: usize) -> &'static str {
    ["mainnet", "stagenet", "testnet"][idx.min(2)]
}

/// Which network and URL Enter connects to. The highlighted pick wins
/// unless the custom field is focused with text in it — otherwise a
/// non-empty default would shadow every list selection (and every pick
/// would dial localhost while looking like seth).
///
/// The list spans every network, so a pick carries its own network: a
/// stagenet host is not a mainnet node, and dialling it as one would only
/// earn a refusal.
fn pick_node(app: &App) -> Option<(usize, String)> {
    if app.focus == Some(tui::Focus::NodeUrl) && !app.node_url.trim().is_empty() {
        return Some((app.network_idx, app.node_url.trim().to_string()));
    }
    let rows = app.node_rows();
    if let Some((net, r)) = rows.get(app.node_sel) {
        return Some((*net, r.url()));
    }
    // The local node is the row after every curated remote on this
    // network; a filter for another one leaves the row out entirely.
    app.local_row_shown()
        .then(|| (app.network_idx, "local".to_string()))
}

fn node_enter(ctx: &Ctx, app: &mut App) -> bool {
    let picked = pick_node(app);
    let Some((net, url)) = picked else {
        app.note(Severity::Err, "no node selected");
        return false;
    };
    // `local` is a keyword, not a URL: it starts this binary's own node.
    if url == "local" {
        if !app.unlocked {
            app.note(
                Severity::Err,
                "open a wallet first — the node needs its network",
            );
            return false;
        }
        app.lock_pane = None;
        app.focus = None;
        launch_local(ctx, app.network_name().to_string(), true);
        return false;
    }
    // A row from another network is a switch as well as a connect. The
    // wallet keys are per network, so an open wallet stays where it is
    // and the pick says why instead of quietly dialling the wrong chain.
    if net != app.network_idx {
        if app.unlocked {
            app.note(
                Severity::Err,
                format!(
                    "on {} — lock the wallet to switch to {}",
                    app.network_name(),
                    net_name(net)
                ),
            );
            return false;
        }
        app.network_idx = net;
        app.note(Severity::Info, format!("network: {}", net_name(net)));
    }
    let url = node_auth::adopt(&nodes::resolve(net, &url));
    app.u_daemon = url.clone();
    app.node_url = url.clone();
    if !app.unlocked {
        app.lock_pane = None;
        app.focus = None;
    }
    connect_daemon(ctx, app, url);
    false
}

/// Enter in Add node: normalize the host, store an optional login, and
/// dial it. Validation leaves the card open with focus on the field to fix.
fn submit_add_node(ctx: &Ctx, app: &mut App) {
    let result = {
        let Some(card) = app.add_node.as_ref() else {
            return;
        };
        let raw = card.url.trim();
        let user = card.user.trim();
        if raw.is_empty() {
            Err((tui::Focus::AddNodeUrl, "enter a node host or URL"))
        } else if user.is_empty() && !card.password.is_empty() {
            Err((
                tui::Focus::AddNodeUser,
                "enter a username for that password",
            ))
        } else {
            let url = nodes::resolve(app.network_idx, raw);
            Ok(node_auth::adopt_login(&url, user, card.password.as_str()))
        }
    };
    let url = match result {
        Ok(url) => url,
        Err((focus, msg)) => {
            app.focus = Some(focus);
            app.note(Severity::Err, msg);
            return;
        }
    };
    app.cancel_add_node();
    app.lock_pane = None;
    app.focus = None;
    app.u_daemon = url.clone();
    app.node_url = url.clone();
    connect_daemon(ctx, app, url);
}

/// `x` on `/local`: stop the child, and only the child.
///
/// The chain on disk is untouched, so the next start resumes from the last
/// block it had instead of bootstrapping again. A start that is still in
/// flight has no handle to terminate yet, so it is told to stop as soon as it
/// has one rather than being forgotten.
/// Run `/bootstrap send`, `/bootstrap stop`, or `/bootstrap receive <ticket>`
/// inside the TUI, automatically pausing and restarting the local mainnet node.
fn run_bootstrap(ctx: &Ctx, app: &mut App, action: Option<String>, ticket: Option<String>) {
    if let Err(e) = xmrtui_core::bootstrap::ensure_mainnet(app.network_name()) {
        toast_err(ctx, e);
        return;
    }

    match action.as_deref() {
        Some("stop") => {
            let tx = {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                let tx = sh.bootstrap_stop.take();
                if tx.is_some() {
                    sh.bootstrap_status = "stopping…".to_string();
                    sh.bootstrap_ticket = None;
                }
                tx
            };
            if let Some(tx) = tx {
                let _ = tx.send(());
                toast(ctx, "Stopping bootstrap sender…");
            } else {
                toast(ctx, "No bootstrap transfer is currently running.");
            }
        }
        Some("send") => {
            app.set_pane(Pane::Local);
            let (already, child) = {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh.bootstrap_stop.is_some() {
                    (true, None)
                } else {
                    (false, sh.local.take())
                }
            };
            if already {
                toast(
                    ctx,
                    "Bootstrap already serving — run /bootstrap stop (or press b in /local) to stop.",
                );
                return;
            }

            let had_child = child.is_some();
            let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
            {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.bootstrap_stop = Some(stop_tx);
                sh.bootstrap_ticket = None;
                sh.bootstrap_status = "pausing local node & indexing mainnet chain…".to_string();
                if let Some(warn) = xmrtui_core::bootstrap::tor_warning(tor::mode()) {
                    sh.say(Severity::Info, format!("{warn} Indexing mainnet chain…"));
                } else {
                    sh.say(
                        Severity::Info,
                        "Pausing local node & indexing mainnet chain…",
                    );
                }
            }

            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let rpc = local::local_rpc_url(xmrtui_core::bootstrap::NETWORK);
                let (height, version) = match local::info(&rpc).await {
                    Ok(info) => (info.height, info.version),
                    Err(_) => (0, "unknown".to_string()),
                };

                if let Some(node) = child {
                    node.shutdown().await;
                }
                let guard = match xmrtui_core::bootstrap::ServiceGuard::pause_if_active() {
                    Ok(g) => g,
                    Err(e) => {
                        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                        sh.bootstrap_stop = None;
                        sh.bootstrap_status = format!("failed: {e}");
                        sh.say(Severity::Err, format!("bootstrap send: {e}"));
                        return;
                    }
                };
                if local::rpc_answers(&rpc) {
                    let _ = guard.resume();
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    sh.bootstrap_stop = None;
                    sh.bootstrap_status = format!("blocked: node still answering on {rpc}");
                    sh.say(
                        Severity::Err,
                        format!("bootstrap send: a mainnet node is still answering on {rpc} — stop it first"),
                    );
                    return;
                }

                let data_root = xmrtui_core::bootstrap::mainnet_data_dir();
                let prog_shared = shared.clone();
                let session = match xmrtui_core::bootstrap::start_send(
                    data_root,
                    height,
                    version,
                    move |ev| {
                        if let xmrtui_core::bootstrap::SendProgress::Indexing {
                            files_done,
                            files_total,
                            ..
                        } = ev
                        {
                            let msg = format!("indexing {files_done}/{files_total} files…");
                            let mut sh = prog_shared.lock().unwrap_or_else(|e| e.into_inner());
                            sh.bootstrap_status = msg.clone();
                            sh.say(Severity::Info, format!("Bootstrap {msg}"));
                        }
                    },
                )
                .await
                {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = guard.resume();
                        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                        sh.bootstrap_stop = None;
                        sh.bootstrap_status = format!("failed: {e}");
                        sh.say(Severity::Err, format!("bootstrap send failed: {e}"));
                        return;
                    }
                };

                copy_osc52(&session.ticket);
                {
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    sh.bootstrap_status =
                        "serving over QUIC/UDP (ticket copied — press b to stop)".to_string();
                    sh.bootstrap_ticket = Some(session.ticket.clone());
                    sh.say(
                        Severity::Ok,
                        "Bootstrap serving (ticket copied to clipboard) — press b in /local to stop",
                    );
                }

                let _ = stop_rx.await;
                session.shutdown().await;
                let _ = guard.resume();
                {
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    sh.bootstrap_stop = None;
                    sh.bootstrap_ticket = None;
                    sh.bootstrap_status.clear();
                    sh.say(
                        Severity::Info,
                        if had_child {
                            "Bootstrap stopped. Press Enter in /local to restart the local node."
                        } else {
                            "Bootstrap stopped."
                        },
                    );
                }
            });
        }
        Some("receive" | "recv") => {
            let Some(ticket) = ticket else {
                toast_err(ctx, "usage: /bootstrap receive <ticket>");
                return;
            };
            app.set_pane(Pane::Local);
            let child = {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.bootstrap_ticket = None;
                sh.bootstrap_status = "connecting over QUIC/UDP…".to_string();
                sh.local.take()
            };
            if let Some(warn) = xmrtui_core::bootstrap::tor_warning(tor::mode()) {
                toast(ctx, format!("{warn} Connecting…"));
            } else {
                toast(ctx, "Connecting to bootstrap sender over QUIC/UDP…");
            }
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                if let Some(node) = child {
                    node.shutdown().await;
                }
                let guard = match xmrtui_core::bootstrap::ServiceGuard::pause_if_active() {
                    Ok(g) => g,
                    Err(e) => {
                        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                        sh.say(Severity::Err, format!("bootstrap receive: {e}"));
                        return;
                    }
                };
                let data_root = xmrtui_core::bootstrap::mainnet_data_dir();
                let prog_shared = shared.clone();
                let res = xmrtui_core::bootstrap::receive_chain(
                    &ticket,
                    data_root,
                    false,
                    |_| Ok(()),
                    move |ev| {
                        let msg = match ev {
                            xmrtui_core::bootstrap::ReceiveProgress::Connecting => {
                                "Bootstrap: connecting over QUIC/UDP…".to_string()
                            }
                            xmrtui_core::bootstrap::ReceiveProgress::ManifestVerified(m) => {
                                format!(
                                    "Bootstrap: verified mainnet height {} ({} files), downloading…",
                                    m.height, m.file_count
                                )
                            }
                            xmrtui_core::bootstrap::ReceiveProgress::Downloading {
                                bytes_done,
                                bytes_total,
                            } => {
                                if bytes_done == 0 {
                                    format!(
                                        "Bootstrap: downloading {:.2} GiB (resumable)…",
                                        bytes_total as f64 / (1024.0 * 1024.0 * 1024.0)
                                    )
                                } else {
                                    "Bootstrap: download verified, exporting…".to_string()
                                }
                            }
                            xmrtui_core::bootstrap::ReceiveProgress::Exporting {
                                files_done,
                                files_total,
                            } => {
                                format!("Bootstrap: exporting {files_done}/{files_total} files…")
                            }
                            xmrtui_core::bootstrap::ReceiveProgress::Swapping => {
                                "Bootstrap: swapping verified chain into place…".to_string()
                            }
                            xmrtui_core::bootstrap::ReceiveProgress::Done(m) => {
                                format!("Bootstrap complete! Installed mainnet height {}.", m.height)
                            }
                        };
                        let mut sh = prog_shared.lock().unwrap_or_else(|e| e.into_inner());
                        sh.bootstrap_status = msg.clone();
                        sh.say(Severity::Info, msg);
                    },
                )
                .await;
                let _ = guard.resume();
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                match res {
                    Ok(m) => {
                        sh.bootstrap_status =
                            format!("complete (mainnet height {})", m.height);
                        sh.say(
                            Severity::Ok,
                            format!("Mainnet bootstrap complete (height {}).", m.height),
                        );
                    }
                    Err(e) => {
                        sh.bootstrap_status = format!("failed: {e}");
                        sh.say(Severity::Err, format!("bootstrap receive failed: {e}"));
                    }
                }
            });
        }
        _ => toast(
            ctx,
            "usage: /bootstrap send  |  /bootstrap stop  |  /bootstrap receive <ticket>",
        ),
    }
}

fn local_stop(ctx: &Ctx) {
    let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
    // Stopped means stopped: the auto-start at the next unlock must not
    // resurrect what the user just turned off. A restart or `/set local
    // on` is the way back.
    sh.local_declined = true;
    if sh.local_starting {
        sh.local_cancel = true;
        sh.say(
            Severity::Info,
            "local node stops when it finishes starting…",
        );
        return;
    }
    if sh.local.is_none() {
        // A unit is not this app's to kill: `s` reports it, and stopping it
        // is systemd's job, because it would come back at the next login.
        if sh.local_service.active {
            let network = sh.local_service_for.clone().unwrap_or_default();
            sh.say(
                Severity::Info,
                format!(
                    "the node runs under systemd — systemctl --user stop {}",
                    local::service_name(&network)
                ),
            );
            return;
        }
        sh.say(Severity::Info, "no local node is running");
        return;
    }
    let was_dialled = sh
        .local
        .as_ref()
        .is_some_and(|node| node.rpc_url == sh.daemon_url);
    // Dropping the handle SIGTERMs the child; `Drop` reaps it off-thread, so
    // the event loop does not wait for the database to flush.
    sh.local = None;
    sh.local_tip = None;
    sh.local_info = None;
    sh.local_rate = 0.0;
    sh.local_log.clear();
    sh.local_error = None;
    if was_dialled {
        // The wallet was pointed at that node: it is not reachable now, and
        // pretending the connection is still up would hide the real cause
        // behind "connection refused" on the next tip check.
        sh.daemon_status = daemon::ConnStatus::Failed;
        sh.daemon_error = "local node stopped".to_string();
        sh.say(
            Severity::Info,
            "local node stopped — its chain is kept; pick a node in /connect",
        );
    } else {
        sh.say(Severity::Info, "local node stopped — its chain is kept");
    }
}

/// Enter on `/local`: start the child, or dial it once it is already up.
/// The one thing it must not do is start a second process, so a running
/// child is a connect — which is what `launch_local` already does.
fn local_enter(ctx: &Ctx, app: &mut App) {
    app.focus = None;
    let url = local::rpc_url(app.network_name());
    let connected = app.local_running
        && app.daemon.url == url
        && app.daemon.status != daemon::ConnStatus::Failed;
    if connected {
        toast(ctx, "already on the local node");
        return;
    }
    // Something already answering is either a service node or a manual
    // one; spawning a child would only fight it for the RPC port. A TCP
    // probe, not `systemctl`: this runs on the event loop.
    if !app.local_running && local::rpc_answers(&url) {
        toast(ctx, "local node is already running — dialling it");
        let url = node_auth::adopt(&url);
        connect_daemon(ctx, app, url);
        return;
    }
    launch_local(ctx, app.network_name().to_string(), true);
}

/// `/service`: the same local child, under the user's systemd instead of this
/// process. Nothing is installed on a bare invocation — writing a unit, and
/// enabling and starting it, is an explicit act.
fn run_service(ctx: &Ctx, network: String, action: Option<String>) {
    let action = action.map(|a| a.to_ascii_lowercase());
    match action.as_deref() {
        None | Some("status") => {
            // `systemctl` can block on a wedged user manager; asking it from
            // here would freeze the TUI, since this is the event loop.
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let asked = network.clone();
                let state = tokio::task::spawn_blocking(move || local::service_state(&asked))
                    .await
                    .unwrap_or_default();
                let unit = local::service_unit_path(&network);
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if !state.installed {
                    sh.say(
                        Severity::Info,
                        format!("no cuprate service for {network} — /service install"),
                    );
                    return;
                }
                let what = match (state.enabled, state.active) {
                    (_, true) => "running",
                    (true, false) => "enabled, stopped",
                    (false, false) => "installed, disabled",
                };
                sh.say(
                    Severity::Info,
                    format!("cuprate service {what} — {}", unit.display()),
                );
            });
        }
        Some("install") => {
            // The lock is released before the toast: `toast_err` takes the
            // same `std::sync::Mutex`, which is not reentrant, so reporting
            // it from inside this block would hang the event loop for good.
            let ours = {
                let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.local.is_some() || sh.local_starting
            };
            if ours {
                toast_err(
                    ctx,
                    "stop this app's local node first (x on /local) — the service needs its port",
                );
                return;
            }
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let result = tokio::task::spawn_blocking({
                    let network = network.clone();
                    move || local::install_service(&network)
                })
                .await;
                report_service(shared, result, |path| {
                    format!("cuprate service installed and started — {}", path.display())
                });
            });
        }
        Some("remove" | "uninstall") => {
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let result = tokio::task::spawn_blocking({
                    let network = network.clone();
                    move || local::remove_service(&network)
                })
                .await;
                report_service(shared, result, |_| {
                    format!("cuprate service removed for {network} — the chain is kept")
                });
            });
        }
        Some(other) => toast_err(
            ctx,
            format!("usage: /service [install|remove|status] — not {other}"),
        ),
    }
}

fn report_service(
    shared: Arc<Mutex<Shared>>,
    result: Result<Result<std::path::PathBuf, String>, tokio::task::JoinError>,
    ok: impl FnOnce(&std::path::PathBuf) -> String,
) {
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    match result {
        Ok(Ok(path)) => sh.say(Severity::Ok, ok(&path)),
        Ok(Err(e)) => sh.say(Severity::Err, format!("service: {e}")),
        Err(e) => sh.say(Severity::Err, format!("service: {e}")),
    }
}

/// `/watch [status|install <password-file> [mins]|remove]`: manage the
/// watch-only background sync & desktop notification timer.
fn run_watch(
    ctx: &Ctx,
    app: &App,
    action: Option<String>,
    arg1: Option<String>,
    arg2: Option<String>,
) {
    let network = app.network_name().to_string();
    let action = action.map(|a| a.to_ascii_lowercase());
    match action.as_deref() {
        None | Some("status") => {
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let asked = network.clone();
                let state = tokio::task::spawn_blocking(move || watch::timer_status(&asked))
                    .await
                    .unwrap_or(watch::TimerState::NotInstalled);
                let unit = watch::timer_unit_path(&network);
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if state == watch::TimerState::NotInstalled {
                    sh.say(
                        Severity::Info,
                        format!(
                            "no watch-only timer for {network} — /watch enable [mins]"
                        ),
                    );
                } else {
                    sh.say(
                        Severity::Info,
                        format!(
                            "watch-only timer {} — {}",
                            state.label(),
                            unit.display()
                        ),
                    );
                }
            });
        }
        Some("enable" | "on") => {
            let interval = match arg1.as_deref() {
                None => watch::DEFAULT_INTERVAL_MINS,
                Some(s) => match s.parse::<u32>() {
                    Ok(m) if m >= 1 => m,
                    _ => {
                        toast_err(ctx, "interval must be a positive number of minutes");
                        return;
                    }
                },
            };
            let (wallet_arc, daemon_url) = {
                let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                let url = if sh.daemon_url.is_empty() {
                    local::rpc_url(&network)
                } else {
                    sh.daemon_url.clone()
                };
                (sh.wallet.clone(), url)
            };
            let Some(wallet_arc) = wallet_arc else {
                toast_err(ctx, "unlock a wallet first");
                return;
            };
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let provisioned = {
                    let w = wallet_arc.lock().await;
                    watch::provision_watch_wallet(&w, &network)
                };
                let (wallet_path, pass_file) = match provisioned {
                    Ok(pair) => pair,
                    Err(e) => {
                        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                        sh.say(Severity::Err, format!("watch: {e}"));
                        return;
                    }
                };
                let net_for_job = network.clone();
                let result = tokio::task::spawn_blocking(move || {
                    watch::install_timer(
                        &net_for_job,
                        &wallet_path,
                        &pass_file,
                        &daemon_url,
                        interval,
                        false,
                    )
                })
                .await;
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                match result {
                    Ok(Ok((_, tmr))) => sh.say(
                        Severity::Ok,
                        format!(
                            "watch-only alerts enabled ({interval}m, view key only) — {}",
                            tmr.display()
                        ),
                    ),
                    Ok(Err(e)) => sh.say(Severity::Err, format!("watch: {e}")),
                    Err(e) => sh.say(Severity::Err, format!("watch: {e}")),
                }
            });
        }
        Some("install") => {
            let Some(pass_arg) = arg1 else {
                toast_err(ctx, "usage: /watch install <password-file> [mins]");
                return;
            };
            let interval = match arg2.as_deref() {
                None => watch::DEFAULT_INTERVAL_MINS,
                Some(s) => match s.parse::<u32>() {
                    Ok(m) if m >= 1 => m,
                    _ => {
                        toast_err(ctx, "interval must be a positive number of minutes");
                        return;
                    }
                },
            };
            let (wallet_arc, daemon_url) = {
                let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                let url = if sh.daemon_url.is_empty() {
                    local::rpc_url(&network)
                } else {
                    sh.daemon_url.clone()
                };
                (sh.wallet.clone(), url)
            };
            let Some(wallet_arc) = wallet_arc else {
                toast_err(ctx, "unlock a watch-only wallet first");
                return;
            };
            let pass_file = PathBuf::from(pass_arg);
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let wallet_path = {
                    let w = wallet_arc.lock().await;
                    if let Err(e) = watch::require_watch_only(&w) {
                        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                        sh.say(Severity::Err, e);
                        return;
                    }
                    w.file.clone()
                };
                let net_for_job = network.clone();
                let result = tokio::task::spawn_blocking(move || {
                    watch::install_timer(
                        &net_for_job,
                        &wallet_path,
                        &pass_file,
                        &daemon_url,
                        interval,
                        false,
                    )
                })
                .await;
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                match result {
                    Ok(Ok((_, tmr))) => sh.say(
                        Severity::Ok,
                        format!(
                            "watch-only timer installed ({interval}m) — {}",
                            tmr.display()
                        ),
                    ),
                    Ok(Err(e)) => sh.say(Severity::Err, format!("watch: {e}")),
                    Err(e) => sh.say(Severity::Err, format!("watch: {e}")),
                }
            });
        }
        Some("remove" | "uninstall" | "disable" | "off") => {
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let net_for_job = network.clone();
                let result =
                    tokio::task::spawn_blocking(move || watch::remove_timer(&net_for_job)).await;
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                match result {
                    Ok(Ok(())) => sh.say(
                        Severity::Ok,
                        format!("watch-only timer removed for {network}"),
                    ),
                    Ok(Err(e)) => sh.say(Severity::Err, format!("watch: {e}")),
                    Err(e) => sh.say(Severity::Err, format!("watch: {e}")),
                }
            });
        }
        Some(other) => toast_err(
            ctx,
            format!("usage: /watch [status|enable [mins]|disable|install <password-file> [mins]|remove] — not {other}"),
        ),
    }
}

/// `r` in the Node pane: ask every listed node for its height and keep the
/// time it took. One node's silence must not hold the rest, so the probes
/// run together and the round is published once, whole.
fn nodes_test(ctx: &Ctx, app: &App) {
    // A second round would race the first one's answers into the same
    // rows; the running round is already the answer to another press.
    let busy = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .node_testing;
    if busy {
        toast_err(ctx, "a node test is already running");
        return;
    }
    // Every row on screen is tested: a filter that hides a network means
    // those probes would be paid for and never seen.
    let urls: Vec<String> = app.node_rows().iter().map(|(_, r)| r.url()).collect();
    let total = urls.len();
    let asked: Vec<String> = urls.clone();
    let shared = ctx.shared.clone();
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.node_testing = true;
        sh.node_health.clear();
        sh.say(Severity::Info, format!("testing {total} nodes…"));
    }
    ctx.rt.spawn(async move {
        let mut handles = Vec::with_capacity(urls.len());
        for (i, url) in urls.into_iter().enumerate() {
            handles.push((i, tokio::spawn(probe_node(url))));
        }
        let mut results: Vec<Option<tui::NodeHealth>> = vec![None; total];
        for (i, handle) in handles {
            if let Ok(answer) = handle.await {
                results[i] = Some(answer);
            }
        }
        let results: Vec<tui::NodeHealth> = results.into_iter().flatten().collect();
        let up = results.iter().filter(|h| h.error.is_empty()).count();
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.node_testing = false;
        // Only the rows just measured are replaced: changing the filter
        // must not throw away the answers for the networks it hid.
        sh.node_health.retain(|h| !asked.contains(&h.url));
        sh.node_health.extend(results);
        sh.say(
            if up == 0 { Severity::Err } else { Severity::Ok },
            format!("{up} of {total} nodes answered — enter connects"),
        );
    });
}

/// Time one node's height, through the same Tor routing a connect uses.
/// The clock stops at the answer, not at the socket: a node that accepts
/// a connection and then says nothing is not fast.
async fn probe_node(url: String) -> tui::NodeHealth {
    let started = Instant::now();
    let wait = if tor::is_onion(&url) {
        ONION_PROBE_WAIT
    } else {
        NODE_PROBE_WAIT
    };
    let ask = async {
        let daemon = xmrtui_core::session::Session::connect_with_timeout(&url, wait)
            .await
            .map_err(|e| e.to_string())?;
        use monero_wallet::interface::ProvidesBlockchainMeta;
        daemon
            .latest_block_number()
            .await
            .map_err(|e| e.to_string())
    };
    match tokio::time::timeout(wait, ask).await {
        Ok(Ok(height)) => tui::NodeHealth {
            url,
            ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
            height: height as u64,
            error: String::new(),
        },
        Ok(Err(e)) => tui::NodeHealth {
            url,
            ms: 0,
            height: 0,
            error: short_error(&e),
        },
        Err(_) => tui::NodeHealth {
            url,
            ms: 0,
            height: 0,
            error: "timed out".to_string(),
        },
    }
}

/// Commands available before a wallet exists. Connecting is just HTTP,
/// so `/node` and `/connect` work locked; everything else is refused with
/// a reason rather than a bare "no".
fn run_command_locked(ctx: &Ctx, app: &mut App, c: cmd::Parsed) -> bool {
    app.prompt.clear();
    app.menu_sel = 0;
    match c {
        cmd::Parsed::WalletDelete { name } => wallet_delete(app, name),
        cmd::Parsed::WalletRename { from, to } => wallet_rename(app, from, to),
        cmd::Parsed::UnlockMode(m, name_arg) => match m {
            cmd::UnlockModeCmd::Open => open_wallet_picker(app, name_arg),
            cmd::UnlockModeCmd::Create => open_unlock_form(app, tui::UnlockMode::Create),
            cmd::UnlockModeCmd::Restore => open_unlock_form(app, tui::UnlockMode::Restore),
        },
        cmd::Parsed::Update { action } => run_update_cmd(ctx, action.as_deref()),
        cmd::Parsed::Debug { clear } => open_debug(app, clear),
        cmd::Parsed::Check {
            txid,
            tx_key,
            address,
        } => check_tx_proof(ctx, app, txid, tx_key, address),
        cmd::Parsed::CheckUsage => toast_err(
            ctx,
            "usage: /check <txid> <tx key> <address> — p in a send copies all three",
        ),
        // A tip is a public address, so it needs no keys: the card opens
        // on the lock screen too, where a new user is most likely to look
        // for it.
        cmd::Parsed::Donate { amount } => app.open_donate_card(amount.as_deref()),
        cmd::Parsed::Network { arg } => network_cmd(ctx, app, arg),
        // A palette is a preference, not wallet state: it works on the
        // lock screen too, which is where a new user first sees the app.
        cmd::Parsed::Lang { name } => match name.as_deref() {
            Some(n) => match i18n::Lang::parse(n) {
                Some(lang) => {
                    i18n::set(lang);
                    i18n::save_current();
                    toast(ctx, format!("language: {} ({})", lang.name(), lang.code()));
                }
                None => toast_err(
                    ctx,
                    "unknown language — try: en, es, fr, de, pt, ru, zh, ja",
                ),
            },
            None => {
                app.open_lang_picker();
            }
        },
        cmd::Parsed::Theme { name } => theme_cmd(ctx, app, name),
        // A cue nobody can hear on demand is a cue nobody knows about.
        cmd::Parsed::Sound { cue } => sound_cmd(ctx, app, cue.as_deref()),
        // Nor is a currency a wallet thing: the welcome screen quotes a
        // price too, so this belongs here beside the theme.
        cmd::Parsed::Fiat { arg } => fiat_cmd(ctx, app, arg.as_deref()),
        // A display toggle, so it works before a wallet is open as well.
        cmd::Parsed::Stealth { arg } => stealth_cmd(ctx, app, arg.as_deref()),
        cmd::Parsed::Connect { arg } => match arg.as_deref() {
            // The network comes from the wallet, so there is nothing to
            // start before one is open.
            Some("local") => app.note(Severity::Err, "open a wallet first — then 5 Node → local"),
            Some(a) => {
                let url = node_auth::adopt(&nodes::resolve(app.network_idx, a));
                app.u_daemon = url.clone();
                app.node_url = url.clone();
                connect_daemon(ctx, app, url);
            }
            None => open_node_list(app),
        },
        cmd::Parsed::Fee { arg } => set_fee_level(ctx, app, arg.as_deref()),
        // Settings are preferences, not wallet state: the welcome screen is
        // exactly where someone decides what the app should quote.
        cmd::Parsed::Set { key, value } => apply_set(ctx, app, &key, &value),
        // A route is not wallet state: choosing Tor before opening a file
        // is the normal order when the node is a `.onion`.
        cmd::Parsed::Tor { arg } => set_tor(ctx, app, arg.as_deref()),
        cmd::Parsed::Close => app.note(Severity::Info, "no wallet is open — nothing to close"),
        cmd::Parsed::Quit => return true,
        _ => app.note(Severity::Err, "that needs an open wallet"),
    }
    false
}

/// `/set <key> <value>`. Split out of the two command handlers because
/// none of these need keys — `/set fiat usd` on the welcome screen has to
/// work, or the price can only be turned on after the wallet is open.
fn apply_set(ctx: &Ctx, app: &mut App, key: &str, value: &str) {
    match key {
        // The key is a credential in the environment, not a setting: a
        // value typed here would sit in the clear in a settings file, and
        // a swap routed by a typo is worse than a restart.
        "key" => {
            let why = if swap::CypherGoat::from_env().ready() {
                "the cyphergoat key comes from CYPHERGOAT_API_KEY, not from here"
            } else {
                "no swap access — set CYPHERGOAT_API_KEY (or .env), or XMRTUI_RELAY, then restart"
            };
            toast_err(ctx, why);
        }
        "theme" => theme_cmd(ctx, app, Some(value.to_string())),
        "fiat" => fiat_cmd(ctx, app, Some(value)),
        "sound" => match value.trim() {
            "on" => {
                app.sound = true;
                toast(ctx, "receive bell on");
            }
            "off" => {
                app.sound = false;
                toast(ctx, "receive bell off — the flash stays");
            }
            _ => toast_err(ctx, "usage: /set sound on|off"),
        },
        "lock" => match value.trim().parse::<u64>() {
            Ok(0) => {
                app.lock_after = Duration::ZERO;
                toast(ctx, "auto-lock off — keys stay open until ⌃L");
            }
            Ok(secs) => {
                app.lock_after = Duration::from_secs(secs);
                // The clock starts now, not at the last key: the command
                // itself is input.
                app.last_input = Instant::now();
                toast(ctx, format!("auto-lock after {secs}s idle"));
            }
            Err(_) => toast_err(ctx, "usage: /set lock <seconds, 0 = off>"),
        },
        "tor" => set_tor(ctx, app, Some(value)),
        "local" => set_local(ctx, app, Some(value)),
        "failover" => match value.trim() {
            "on" => {
                ctx.shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .failover = true;
                toast(ctx, "node failover on");
            }
            "off" => {
                ctx.shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .failover = false;
                toast(
                    ctx,
                    "node failover off — a dead node is reported, not replaced",
                );
            }
            _ => toast_err(ctx, "usage: /set failover on|off"),
        },
        "swap" => set_swap(ctx, app, value),
        "swap-save" => match value.trim() {
            "on" => {
                swap::set_swap_save(true);
                toast(ctx, "swap order saving on");
            }
            "off" => {
                swap::set_swap_save(false);
                app.swap.history.clear();
                let wallet_arc = ctx.shared.lock().ok().and_then(|mut sh| {
                    sh.swap_history.clear();
                    sh.wallet.clone()
                });
                ctx.rt.spawn(async move {
                    if let Some(w_arc) = wallet_arc {
                        let mut w = w_arc.lock().await;
                        if !w.swap_history.is_empty() {
                            w.swap_history.clear();
                            let _ = wallet::save(&w);
                        }
                    }
                });
                toast(ctx, "swap order saving off — saved orders cleared");
            }
            _ => toast_err(ctx, "usage: /set swap-save on|off"),
        },
        "auto-update" => set_auto_update(ctx, value),
        _ => toast_err(
            ctx,
            "usage: /set theme|fiat|lock|sound|tor|local|swap|swap-save|failover|auto-update <value>",
        ),
    }
}

fn set_auto_update(ctx: &Ctx, value: &str) {
    match value.trim() {
        "on" => match update::set_auto_update(true) {
            Ok(()) => toast(ctx, "auto-update on — checks for new releases on launch"),
            Err(e) => toast_err(ctx, format!("auto-update: {e}")),
        },
        "off" => match update::set_auto_update(false) {
            Ok(()) => toast(ctx, "auto-update off — run /update to check manually"),
            Err(e) => toast_err(ctx, format!("auto-update: {e}")),
        },
        _ => toast_err(ctx, "usage: /set auto-update on|off"),
    }
}

fn run_update_cmd(ctx: &Ctx, action: Option<&str>) {
    match action {
        Some("on") => set_auto_update(ctx, "on"),
        Some("off") => set_auto_update(ctx, "off"),
        None => {
            toast(ctx, "checking for updates…");
            spawn_auto_update(ctx, true);
        }
        Some(_) => toast_err(ctx, "usage: /update [on|off]"),
    }
}

fn spawn_auto_update(ctx: &Ctx, manual: bool) {
    let shared = ctx.shared.clone();
    let current = env!("CARGO_PKG_VERSION").to_string();
    ctx.rt.spawn(async move {
        let res = update::check_and_update(&current).await;
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        match res {
            Ok(update::UpdateOutcome::Updated { to, .. }) => {
                sh.say(
                    Severity::Ok,
                    format!("updated to {to} — restart xmrtui to use the new version"),
                );
            }
            Ok(update::UpdateOutcome::Available { latest, reason }) => {
                sh.say(
                    Severity::Info,
                    format!("xmrtui {latest} available ({reason})"),
                );
            }
            Ok(update::UpdateOutcome::UpToDate { current, .. }) => {
                if manual {
                    sh.say(Severity::Ok, format!("xmrtui v{current} is up to date"));
                }
            }
            Err(e) => {
                if manual {
                    sh.say(Severity::Err, format!("update failed: {e}"));
                }
            }
        }
    });
}

/// `/set swap cyphergoat|ghostswap`: which service new quotes are asked
/// of this session. The choice is never written down — which counterparty
/// someone traded with is not a setting this app keeps.
fn set_swap(ctx: &Ctx, app: &mut App, value: &str) {
    match swap::parse_rail(Some(value)) {
        Ok(rail) => switch_rail(ctx, app, rail),
        Err(e) => toast_err(ctx, e),
    }
}

/// Point new quotes at another rail. A switch throws the quote on screen
/// away — it was priced by the other service — but a live trade is left
/// alone: it belongs to the rail that made it, and refreshing it asks
/// there regardless of this choice.
fn switch_rail(ctx: &Ctx, app: &mut App, rail: swap::Rail) {
    if app.swap.rail == rail {
        toast(ctx, format!("swaps already via {}", rail.label()));
        return;
    }
    if rail == swap::Rail::GhostSwap && !swap::GhostSwap::from_env().ready() {
        toast_err(ctx, swap::NO_KEY_GHOST);
        return;
    }
    if let Ok(mut sh) = ctx.shared.lock() {
        sh.swap_rate = None;
        sh.swap_msg.clear();
    }
    app.swap.rail = rail;
    app.swap.rate = None;
    app.swap.message.clear();
    app.quote_sel = 0;
    toast(ctx, format!("swaps via {} — enter to quote", rail.label()));
}

/// `g` on the swap pane: toggle between CypherGoat and GhostSwap.
fn toggle_swap_rail(ctx: &Ctx, app: &mut App) {
    let next = match app.swap.rail {
        swap::Rail::CypherGoat => swap::Rail::GhostSwap,
        swap::Rail::GhostSwap => swap::Rail::CypherGoat,
    };
    switch_rail(ctx, app, next);
}

/// `f` on the swap pane: toggle between Floating and Fixed rate.
fn toggle_swap_rate_mode(ctx: &Ctx, app: &mut App) {
    let next = app.swap.rate_mode.toggle();
    if next.is_fixed() && app.swap.rail == swap::Rail::GhostSwap {
        toast_err(
            ctx,
            "fixed rate is only available on CypherGoat — press g to switch rail",
        );
        return;
    }
    if let Ok(mut sh) = ctx.shared.lock() {
        sh.swap_rate = None;
        sh.swap_msg.clear();
    }
    app.swap.rate_mode = next;
    app.swap.rate = None;
    app.swap.message.clear();
    app.quote_sel = 0;
    toast(
        ctx,
        format!("swap rate: {} — enter to quote", next.label()),
    );
}

/// `/set local [on|off]`: whether the local node is preferred at unlock.
///
/// A bare command reports. Turning it on starts the node now when a wallet
/// is open — the setting would otherwise wait for the next unlock, and
/// someone who just asked for local should not be told to come back later.
/// Turning it off leaves a running child alone: `x` on `/local` stops it,
/// and the chain on disk is kept either way.
fn set_local(ctx: &Ctx, app: &mut App, value: Option<&str>) {
    match value.map(str::trim) {
        Some("on") => {
            app.local_auto = Some(true);
            save_local_auto(true);
            // Asking for it again undoes an `x` from this session; the
            // stop only refuses the start nobody asked for.
            ctx.shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .local_declined = false;
            if app.unlocked {
                let dial_now = app.daemon.url.is_empty();
                launch_local(ctx, app.network_name().to_string(), dial_now);
            } else {
                toast(ctx, "local node preferred — starts at the next unlock");
            }
        }
        Some("off") => {
            app.local_auto = Some(false);
            save_local_auto(false);
            toast(
                ctx,
                "local node not started at unlock — x on /local stops a running one",
            );
        }
        Some("") | None => {
            let state = match app.local_auto {
                Some(true) => "preferred at unlock",
                Some(false) => "started only on request",
                None => "starts at unlock once its chain exists",
            };
            toast(ctx, format!("local node: {state}"));
        }
        _ => toast_err(ctx, "usage: /set local on|off"),
    }
}

/// `/tor [on|off|only]`, also spelled `/set tor <value>`.
///
/// The setting applies to the next dial: an open connection is not moved
/// under the user, and a `.onion` URL refused a moment ago works on the
/// next `/connect`.
///
/// A bare `/tor` reports rather than switching. The mode alone is a claim
/// about the machine, so the report also probes the SOCKS port: `/set tor
/// on` on a box with no Tor used to look successful, and the next daemon
/// dial or swap was where that turned out not to be true.
///
/// Turning Tor on starts a proxy when none is answering — the mode is
/// useless without one, and the app that just asked for Tor is the right
/// place to supply it. See [`tor::start_local`] for what it tries.
fn set_tor(ctx: &Ctx, app: &mut App, value: Option<&str>) {
    let socks = tor::socks_addr();
    let Some(value) = value else {
        let mode = match app.tor {
            tor::Mode::Off => "tor off — daemons dial direct".to_string(),
            tor::Mode::On => {
                format!("tor on via {socks} — onion daemons through it, clearnet direct")
            }
            tor::Mode::Only => format!("tor only via {socks} — clearnet daemons refused"),
        };
        toast(ctx, format!("{mode} — /tor on|off|only"));
        if app.tor != tor::Mode::Off {
            let shared = ctx.shared.clone();
            ctx.rt.spawn(async move {
                let started = Instant::now();
                let (level, msg) = match tor::reachable().await {
                    Ok(()) => (
                        Severity::Ok,
                        format!(
                            "tor socks {socks}: accepting connections ({} ms)",
                            started.elapsed().as_millis()
                        ),
                    ),
                    // The report is also where a missing proxy is fixed.
                    Err(_) => {
                        shared
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .tor_state
                            .starting = true;
                        let start = tor::start_local().await;
                        shared
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .tor_state
                            .starting = false;
                        match start {
                            Ok(msg) => (Severity::Ok, msg),
                            Err(e) => (Severity::Err, e),
                        }
                    }
                };
                shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .say(level, msg);
            });
        }
        return;
    };
    match tor::Mode::parse(value) {
        Some(m) => match tor::set_mode(m) {
            Ok(()) => {
                app.tor = m;
                toast(
                    ctx,
                    match m {
                        tor::Mode::Off => "tor off — onion daemons refused".to_string(),
                        tor::Mode::On => {
                            format!("tor via {socks} — onion daemons through it, clearnet direct")
                        }
                        tor::Mode::Only => {
                            format!("tor only via {socks} — clearnet daemons refused")
                        }
                    },
                );
                if m == tor::Mode::Off {
                    // Only a proxy this app spawned is recorded, so a
                    // system Tor or one the user runs stays up.
                    let shared = ctx.shared.clone();
                    ctx.rt.spawn(async move {
                        let (level, msg) = match tor::stop_local().await {
                            Ok(Some(pid)) => (
                                Severity::Info,
                                format!("stopped tor (pid {pid}) — this app started it"),
                            ),
                            Ok(None) => (
                                Severity::Info,
                                format!("tor left running — this app did not start the proxy at {socks}"),
                            ),
                            Err(e) => (Severity::Err, e),
                        };
                        shared.lock().unwrap_or_else(|e| e.into_inner()).say(level, msg);
                    });
                } else {
                    // The saved mode is only half the switch: a proxy has to
                    // be there for it to mean anything.
                    start_tor(ctx, false);
                }
            }
            Err(e) => toast_err(ctx, &e),
        },
        None => toast_err(ctx, "usage: /tor on|off|only"),
    }
}

/// Bring a local Tor up off the event loop and report how it went.
///
/// `quiet_if_up` is the launch case: a proxy that already answers — the
/// system service, Tor Browser, another terminal — is the expected state,
/// so it needs no notice. From `/tor on` the answer is worth saying either
/// way, because it is the reply to the command. [`tor::start_local`] is
/// what actually tries, and a proxy that already answers is left alone.
fn start_tor(ctx: &Ctx, quiet_if_up: bool) {
    ctx.shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .tor_state
        .starting = true;
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        if quiet_if_up && tor::reachable().await.is_ok() {
            shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .tor_state
                .starting = false;
            return;
        }
        let (level, msg) = match tor::start_local().await {
            Ok(msg) => (Severity::Ok, msg),
            Err(e) => (Severity::Err, e),
        };
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.tor_state.starting = false;
        sh.say(level, msg);
    });
}

/// Keep the Node pane's Tor line current.
///
/// The state is measured off the event loop: a draw only reads it, and a
/// SOCKS probe per frame would be a connect every 100ms for a line that
/// changes every few seconds.
/// Keep `/local`'s service row live without ever calling `systemctl` from
/// the event loop: a user manager that stops answering would freeze the TUI
/// with the terminal still in raw mode, and Ctrl+C would not be read.
fn spawn_local_service_poll(ctx: &Ctx) {
    let shared = ctx.shared.clone();
    let stop = ctx.stop.clone();
    ctx.rt.spawn(async move {
        loop {
            let network = shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .local_service_network
                .clone();
            if let Some(network) = network {
                let asked = network.clone();
                let state = tokio::task::spawn_blocking(move || local::service_state(&asked))
                    .await
                    .unwrap_or_default();
                let start_details = {
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    // A pane closed while the answer was in flight needs no
                    // update; the row will be refreshed on the next visit.
                    if sh.local_service_network.is_some() {
                        sh.local_service = state;
                        sh.local_service_for = Some(network.clone());
                    }
                    // A unit answers the same RPC a child does, so the pane
                    // gets the same numbers from its `get_info`. Everything
                    // that reads them lives in `local_poll`, which needs to be
                    // started here because a service has no launch handle.
                    let start = sh.local_service_network.is_some()
                        && state.active
                        && sh.local.is_none()
                        && !sh.local_service_detail;
                    if start {
                        sh.local_service_detail = true;
                    }
                    start
                };
                if start_details {
                    tokio::spawn(local_poll(
                        shared.clone(),
                        local::rpc_url(&network),
                        network,
                        stop.clone(),
                        LocalSource::Service,
                    ));
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(tui::SERVICE_REFRESH) => {}
                _ = stop.wait() => break,
            }
        }
    });
}

fn spawn_tor_poll(ctx: &Ctx) {
    let shared = ctx.shared.clone();
    let stop = Arc::clone(&ctx.stop);
    ctx.rt.spawn(async move {
        loop {
            if stop.requested() {
                break;
            }
            let mode = tor::mode();
            let (up, bootstrap) = if mode == tor::Mode::Off {
                (None, None)
            } else {
                let up = tor::reachable().await.is_ok();
                (Some(up), tor::bootstrap())
            };
            {
                let mut sh = lock_shared(&shared);
                sh.tor_state.up = up;
                sh.tor_state.bootstrap = bootstrap;
            }
            tokio::select! {
                _ = tokio::time::sleep(TOR_POLL) => {}
                _ = stop.wait() => break,
            }
        }
    });
}

/// `/fee [level]`: the priority the next quote and send are built at. It
/// is a preference, so it works before a wallet is open — nothing about
/// it needs keys, and choosing it early is the point. Bare `/fee` opens
/// the picker; a named level applies straight away.
fn set_fee_level(ctx: &Ctx, app: &mut App, arg: Option<&str>) {
    let Some(a) = arg else {
        app.open_fee_picker();
        return;
    };
    match FeeLevel::from_name(a) {
        Some(level) => apply_fee_level(ctx, app, level),
        None => toast_err(ctx, "usage: /fee [low|normal|elevated|priority]"),
    }
}

/// Keep the highlighted priority from the picker.
fn fee_enter(ctx: &Ctx, app: &mut App) {
    if let Some(level) = app.take_fee_picker() {
        apply_fee_level(ctx, app, level);
    }
}

fn apply_fee_level(ctx: &Ctx, app: &mut App, level: FeeLevel) {
    // A screen already showing a quoted fee paid for the old level; keep
    // the two from disagreeing by dropping the quote.
    let quoted = app.send_confirm.take().is_some();
    app.send_prebuilt = None;
    app.fee_level = level;
    save_fee_level(level);
    toast(
        ctx,
        format!(
            "fee priority: {}{}",
            level.name(),
            if quoted {
                " — review the send again"
            } else {
                ""
            }
        ),
    );
}

/// Run a parsed slash command. Returns true to quit.
fn run_command(ctx: &Ctx, app: &mut App, c: cmd::Parsed) -> bool {
    app.prompt.clear();
    app.menu_sel = 0;
    match c {
        cmd::Parsed::Send {
            amount,
            dest,
            from,
            multi,
        } => {
            if let Some(spec) = from.as_deref() {
                match wallet::SendSource::parse(spec) {
                    Ok(s) => {
                        app.s_from = match s {
                            wallet::SendSource::Aggregate => String::new(),
                            s => s.label(),
                        };
                    }
                    Err(e) => {
                        toast_err(ctx, e);
                        return false;
                    }
                }
            } else if !multi && (amount.is_some() || dest.is_some()) {
                app.s_from.clear();
            }
            if let Some(a) = amount {
                app.s_amount = a;
            }
            if let Some(d) = dest {
                app.s_addr = d;
            }
            // A typed send is not a sweep, even if the last one was.
            app.sweeping = false;
            app.sweep_below = None;
            app.sweep_tx = None;
            app.set_pane(Pane::Send);
            if multi {
                // `/send +`: a batch is opened rather than guessed at
                // from a syntax nobody would remember.
                app.open_multi_send();
            } else if !app.s_amount.is_empty() && !app.s_addr.is_empty() {
                // A non-default fiat quote is fetched between frames; keep
                // the filled form up until it arrives instead of refusing a
                // valid amount just because the rate is still in flight.
                let pending = price::detect_currency(&app.s_amount)
                    .filter(|ccy| {
                        !app
                            .send_quote_for(&app.s_amount)
                            .is_some_and(|q| q.currency.eq_ignore_ascii_case(ccy))
                    })
                    .map(str::to_uppercase);
                if let Some(ccy) = pending {
                    app.focus = Some(tui::Focus::SAddr);
                    app.note(
                        Severity::Info,
                        format!("fetching XMR/{ccy} price — enter when it arrives"),
                    );
                } else {
                    send_review(ctx, app);
                }
            } else {
                app.focus = Some(tui::Focus::SAddr);
            }
        }
        cmd::Parsed::SweepUsage => toast_err(
            ctx,
            "usage: /sweep <address> [below <xmr>] [tx <txid>] [from <source>] — empties the wallet or one address",
        ),
        cmd::Parsed::Outputs => app.set_pane(Pane::Outputs),
        cmd::Parsed::Account { action, label } => account_cmd(ctx, app, action, label),
        cmd::Parsed::Local => app.set_pane(Pane::Local),
        cmd::Parsed::MinerPool { addr } => {
            app.set_pane(Pane::Miner);
            app.miner_pool = addr.clone();
            {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.miner_pool = addr.clone();
            }
            if let Some(pool) = addr {
                toast(
                    ctx,
                    format!("miner pool set to {pool} — press enter to mine"),
                );
            } else {
                toast(ctx, "miner set to solo mode — press enter to mine");
            }
        }
        cmd::Parsed::Miner { threads } => {
            app.set_pane(Pane::Miner);
            if let Some(n) = threads
                .as_deref()
                .and_then(|t| t.parse::<usize>().ok())
                .filter(|n| *n > 0)
            {
                app.miner_threads = n;
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.miner_threads = n;
            }
        }
        cmd::Parsed::Service { action } => run_service(ctx, app.network_name().to_string(), action),
        cmd::Parsed::Bootstrap { action, ticket } => run_bootstrap(ctx, app, action, ticket),
        cmd::Parsed::Watch { action, arg1, arg2 } => {
            run_watch(ctx, app, action, arg1, arg2);
        }
        cmd::Parsed::Check {
            txid,
            tx_key,
            address,
        } => check_tx_proof(ctx, app, txid, tx_key, address),
        cmd::Parsed::CheckUsage => toast_err(
            ctx,
            "usage: /check <txid> <tx key> <address> — p in a send copies all three",
        ),
        cmd::Parsed::Donate { amount } => app.open_donate_card(amount.as_deref()),
        cmd::Parsed::Sweep {
            dest,
            below,
            tx,
            from,
        } => {
            // The bound is parsed here, where the network is known and a
            // usage message can be shown; the core takes piconero.
            let below = match below.as_deref() {
                None => None,
                Some(xmr) => match wallet::parse_xmr(xmr) {
                    Ok(p) if p > 0 => Some(p),
                    _ => {
                        toast_err(
                            ctx,
                            "usage: /sweep <address> [below <xmr>] [tx <txid>] [from <source>]",
                        );
                        return false;
                    }
                },
            };
            let tx = match tx.as_deref() {
                None => None,
                Some(raw) => {
                    let s = raw.trim().trim_start_matches("0x");
                    let mut bytes = [0u8; 32];
                    if s.len() != 64
                        || !s.chars().all(|c| c.is_ascii_hexdigit())
                        || hex::decode_to_slice(s, &mut bytes).is_err()
                    {
                        toast_err(ctx, "tx must be a 64-character hex txid");
                        return false;
                    }
                    Some(bytes)
                }
            };
            let source = match from.as_deref() {
                None => wallet::SendSource::Aggregate,
                Some(spec) => match wallet::SendSource::parse(spec) {
                    Ok(s) => s,
                    Err(e) => {
                        toast_err(ctx, e);
                        return false;
                    }
                },
            };
            // Clear the batch form first: a sweep has one destination and
            // no amount, so rows left over from a `/send +` are not part
            // of it.
            app.s_multi = false;
            app.s_rows = vec![tui::SendRow::default()];
            app.s_row = 0;
            app.s_amount.clear();
            app.s_addr = dest;
            app.send_confirm = None;
            app.send_prebuilt = None;
            app.set_pane(Pane::Send);
            // After `set_pane`, which drops sweep mode when it changes
            // panes.
            app.sweeping = true;
            app.sweep_below = below;
            app.sweep_tx = tx;
            app.s_from = match source {
                wallet::SendSource::Aggregate => String::new(),
                s => s.label(),
            };
            let network = ctx.shared.lock().unwrap_or_else(|e| e.into_inner()).network;
            if wallet::addr_valid(network, &app.s_addr) {
                send_review(ctx, app);
            } else {
                app.focus = Some(tui::Focus::SAddr);
            }
        }
        cmd::Parsed::Receive { arg } => match arg.as_deref() {
            // A word picks what to show; a number picks one of the
            // addresses that already exist — handed out here, or one the
            // chain shows from a CLI wallet, which is how an old address
            // gets reused. An index that exists nowhere is refused rather
            // than shown: an address on screen reads as one you can
            // paste, and that one would be handed out later.
            Some(a) if a.eq_ignore_ascii_case("new") || a.eq_ignore_ascii_case("next") => {
                issue_subaddress(ctx, app, false);
            }
            Some(a) if a.eq_ignore_ascii_case("main") => {
                app.receive_index = Some(0);
                app.set_pane(Pane::Receive);
            }
            Some(a) => match a.parse::<u32>() {
                Ok(n) if n <= app.view.known => {
                    app.receive_index = Some(n);
                    app.set_pane(Pane::Receive);
                }
                Ok(_) => toast_err(
                    ctx,
                    format!(
                        "no address {} — /receive new hands out 0/{}",
                        app.view.known + 1,
                        app.view.known + 1
                    ),
                ),
                Err(_) => toast_err(ctx, "usage: /receive [new|main|<index>]"),
            },
            None => app.set_pane(Pane::Receive),
        },
        // `/request` and `a` are one surface: the argument only prefills
        // the card, so there is no way to set an amount nobody looked at.
        cmd::Parsed::Request { amount } => app.open_request_card(amount.as_deref()),
        cmd::Parsed::Swap => {
            app.set_pane(Pane::Swap);
            // The pair is what the rest of the pane hangs on, and Enter on
            // a side opens its list, so the cursor starts there; the
            // amount is reached by Tab and is where Enter quotes.
            app.focus = Some(tui::Focus::SwFrom);
            swap_load_assets(ctx, app);
        }
        cmd::Parsed::Connect { arg } => match arg.as_deref() {
            Some("local") => launch_local(ctx, app.network_name().to_string(), true),
            Some(a) => {
                let url = node_auth::adopt(&nodes::resolve(app.network_idx, a));
                let url = connect_daemon(ctx, app, url);
                app.node_url = url;
            }
            None => {
                app.set_pane(Pane::Node);
                app.node_sel = 0;
            }
        },
        cmd::Parsed::Network { arg } => network_cmd(ctx, app, arg),
        cmd::Parsed::Lang { name } => match name.as_deref() {
            Some(n) => match i18n::Lang::parse(n) {
                Some(lang) => {
                    i18n::set(lang);
                    i18n::save_current();
                    toast(ctx, format!("language: {} ({})", lang.name(), lang.code()));
                }
                None => toast_err(
                    ctx,
                    "unknown language — try: en, es, fr, de, pt, ru, zh, ja",
                ),
            },
            None => {
                app.open_lang_picker();
            }
        },
        cmd::Parsed::Theme { name } => theme_cmd(ctx, app, name),
        cmd::Parsed::Sound { cue } => sound_cmd(ctx, app, cue.as_deref()),
        cmd::Parsed::Fiat { arg } => fiat_cmd(ctx, app, arg.as_deref()),
        cmd::Parsed::Stealth { arg } => stealth_cmd(ctx, app, arg.as_deref()),
        cmd::Parsed::Set { key, value } => apply_set(ctx, app, &key, &value),
        cmd::Parsed::Tor { arg } => set_tor(ctx, app, arg.as_deref()),
        cmd::Parsed::Sort { key, dir } => {
            let key = match key.as_deref() {
                Some(k) => match tui::HistSort::from_arg(k) {
                    Some(k) => Some(k),
                    None => {
                        toast_err(
                            ctx,
                            "usage: /sort [date|amount|fiat|address|direction] [asc|desc]",
                        );
                        app.prompt.clear();
                        return false;
                    }
                },
                None => None,
            };
            let desc = match dir.as_deref().map(str::to_lowercase).as_deref() {
                Some("asc") | Some("oldest") | Some("lowest") => Some(false),
                Some("desc") | Some("newest") | Some("highest") => Some(true),
                Some(_) => {
                    toast_err(ctx, "direction is asc or desc");
                    app.prompt.clear();
                    return false;
                }
                None => None,
            };
            let msg = app.sort_cmd(key, desc);
            toast(ctx, msg);
        }
        cmd::Parsed::Fee { arg } => set_fee_level(ctx, app, arg.as_deref()),
        cmd::Parsed::Note { text } => note_selected(ctx, app, &text),
        cmd::Parsed::Name { text } => name_address(ctx, app, &text),
        cmd::Parsed::Find { text } => find_history(ctx, app, &text),
        cmd::Parsed::Contact { rest } => contact_cmd(ctx, app, &rest),
        cmd::Parsed::Export { path } => export_csv_cmd(ctx, path),
        cmd::Parsed::Backup { path } => backup_wallet_cmd(ctx, path),
        cmd::Parsed::KeyImages { action, path } => key_images_cmd(ctx, action, path),
        cmd::Parsed::Copy => copy_key(ctx, app),
        cmd::Parsed::Password => app.open_password_change(),
        cmd::Parsed::Seed => app.open_seed_card(),
        cmd::Parsed::Keys => export_keys_cmd(ctx, app),
        cmd::Parsed::Lock => lock_wallet(ctx, app),
        cmd::Parsed::Close => close_wallet(ctx, app),
        cmd::Parsed::Save => save_now(ctx),
        cmd::Parsed::Rescan { height } => rescan(ctx, height),
        cmd::Parsed::UnlockMode(cmd::UnlockModeCmd::Open, name) => {
            switch_wallet(ctx, app, name)
        }
        cmd::Parsed::UnlockMode(_, _) => toast_err(ctx, "close the wallet first — /close"),
        // The file being deleted or renamed may be the one the wallet is
        // writing to; lock first, so nothing is saved over the change.
        cmd::Parsed::WalletDelete { .. } | cmd::Parsed::WalletRename { .. } => {
            toast_err(ctx, "lock the wallet first — /lock")
        }
        cmd::Parsed::Update { action } => run_update_cmd(ctx, action.as_deref()),
        cmd::Parsed::Debug { clear } => open_debug(app, clear),
        cmd::Parsed::Quit => return true,
    }
    false
}

fn network_cmd(ctx: &Ctx, app: &mut App, arg: Option<String>) {
    if app.unlocked {
        toast(
            ctx,
            format!("on {} — reopen wallet to switch", app.network_name()),
        );
        app.prompt.clear();
        return;
    }
    let Some(arg) = arg else {
        app.open_network_picker();
        return;
    };
    let target = match arg.to_lowercase().as_str() {
        "mainnet" | "main" => 0usize,
        "stagenet" | "stage" => 1,
        "testnet" | "test" => 2,
        _ => {
            app.note(Severity::Err, "usage: /network mainnet|stagenet|testnet");
            app.prompt.clear();
            return;
        }
    };
    apply_network(ctx, app, target, app.network_idx);
    app.prompt.clear();
}

fn network_enter(ctx: &Ctx, app: &mut App) {
    if let Some((chosen, origin)) = app.take_network_picker() {
        apply_network(ctx, app, chosen, origin);
    }
}

fn apply_network(ctx: &Ctx, app: &mut App, target: usize, before: usize) {
    app.network_idx = target.min(2);
    // A local node runs one chain, so a network change is the one case where
    // a running child cannot follow: stop it instead of leaving a mainnet
    // node under a stagenet screen. Its data stays, so switching back and
    // starting again resumes where it left off.
    if app.network_idx != before {
        let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        let was = sh.local.is_some();
        sh.local = None;
        sh.local_cancel = sh.local_starting;
        sh.local_tip = None;
        sh.local_info = None;
        sh.local_rate = 0.0;
        sh.local_log.clear();
        sh.local_error = None;
        if was {
            sh.say(
                Severity::Info,
                "local node stopped — it synced another network; its chain is kept",
            );
        }
    }
}

/// `~/.xmrtui/theme`: the last palette chosen, one name, no config file to
/// parse. A theme is a preference, not state — a missing or unreadable
/// file just means the default.
fn theme_path() -> std::path::PathBuf {
    xmrtui_core::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".xmrtui")
        .join("theme")
}

fn fee_path() -> std::path::PathBuf {
    xmrtui_core::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".xmrtui")
        .join("fee")
}

/// The priority chosen last time, `normal` if none was ever chosen. A
/// wallet's fee preference is not a property of the wallet file: it
/// belongs to the person, so it lives beside the theme.
fn load_fee_level() -> FeeLevel {
    let Ok(name) = std::fs::read_to_string(fee_path()) else {
        return FeeLevel::default();
    };
    FeeLevel::from_name(name.trim()).unwrap_or_default()
}

fn save_fee_level(level: FeeLevel) {
    let path = fee_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, level.name());
}

fn fiat_path() -> std::path::PathBuf {
    xmrtui_core::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".xmrtui")
        .join("fiat")
}

fn fiat_favorites_path() -> std::path::PathBuf {
    fiat_path().with_file_name("fiat-favorites")
}

/// The currencies pinned to the top of `/fiat`, one code per line. A
/// currency this build no longer quotes is dropped rather than kept as a
/// row that cannot be selected, and anything unparsable is skipped: a
/// stray line is not a reason to start without a list.
fn load_fiat_favorites() -> Vec<&'static str> {
    let Ok(text) = std::fs::read_to_string(fiat_favorites_path()) else {
        return Vec::new();
    };
    let mut out: Vec<&'static str> = Vec::new();
    for line in text.lines() {
        if let Some(code) = price::currency(line.trim()) {
            if !out.contains(&code) {
                out.push(code);
            }
        }
    }
    out
}

fn save_fiat_favorites(codes: &[&'static str]) {
    let path = fiat_favorites_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut text = codes.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    let _ = std::fs::write(&path, text);
}

/// The currency chosen last time. A first run quotes USD: a price in the
/// title is the default view, and `/set fiat off` is how someone opts
/// out of the request — `off` and an unknown word both read as no poll.
fn load_fiat() -> Option<String> {
    match std::fs::read_to_string(fiat_path()) {
        Ok(name) => price::currency(name.trim()).map(str::to_string),
        Err(_) => Some("usd".to_string()),
    }
}

fn node_path() -> std::path::PathBuf {
    xmrtui_core::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".xmrtui")
        .join("node")
}

/// The daemon that last answered on `network`, from a file of
/// `<network> <url>` rows. A host is public, so this is a preference like
/// the theme, not wallet state; a row that does not parse is skipped
/// rather than failing startup.
fn node_row(text: &str, network: &str) -> Option<String> {
    text.lines()
        .filter_map(|line| line.split_once(' '))
        .rfind(|(net, url)| *net == network && !url.trim().is_empty())
        .map(|(_, url)| url.trim().to_string())
}

/// The file with `network` set to `url`, other networks' rows kept: a
/// stagenet host is meaningless on mainnet, so each network remembers its
/// own instead of one row being overwritten every switch.
fn node_rows(text: &str, network: &str, url: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        match line.split_once(' ') {
            Some((net, _)) if net == network => {}
            Some(_) => {
                out.push_str(line);
                out.push('\n');
            }
            None => {}
        }
    }
    out.push_str(network);
    out.push(' ');
    out.push_str(url);
    out.push('\n');
    out
}

fn load_node(network: &str) -> Option<String> {
    let text = std::fs::read_to_string(node_path()).ok()?;
    node_row(&text, network)
}

fn save_node(network: &str, url: &str) {
    // A URL with a space or newline in it would not survive a reload.
    // Refusing quietly is right: the connection itself still works, and
    // nothing on screen asked for the file.
    if url.is_empty() || url.split_whitespace().count() != 1 {
        return;
    }
    let path = node_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::write(&path, node_rows(&text, network, url));
}

fn local_path() -> std::path::PathBuf {
    xmrtui_core::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".xmrtui")
        .join("local")
}

/// `on` / `off`, and nothing else. An absent file is `None`: this machine
/// never chose, so whether to start is decided by the chain on disk.
fn local_pref(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

fn local_auto_on() -> Option<bool> {
    std::fs::read_to_string(local_path())
        .ok()
        .and_then(|text| local_pref(&text))
}

fn save_local_auto(on: bool) {
    let path = local_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, if on { "on\n" } else { "off\n" });
}

/// A local start is the choice that makes it preferred from then on, but
/// only when the choice was never made: an explicit `/set local off` is
/// not undone by one manual start.
fn mark_local_used() {
    if !local_path().exists() {
        save_local_auto(true);
    }
}

/// Whether this unlock should start the local node.
///
/// `forced` (`--local-node`) wins. `disabled` (`--no-local-node`) and a
/// session stop (`x` on `/local`) lose to nothing. An explicit `off`
/// keeps it off. Otherwise local is preferred when the node this network
/// was last on is the local one (`saved_local`: the previous node must be
/// reconnected and only the child can answer) or when its chain is
/// already on disk (`has_chain`). A machine that has never run it stays
/// remote-only, because a 200–300 GB mainnet sync is a choice.
fn local_auto_plan(
    forced: bool,
    disabled: bool,
    pref: Option<bool>,
    declined: bool,
    saved_local: bool,
    has_chain: bool,
) -> bool {
    if forced {
        return true;
    }
    if disabled || declined || pref == Some(false) {
        return false;
    }
    saved_local || pref == Some(true) || has_chain
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Fetch one quote and keep it only if the currency is still the wanted
/// one: a `/set fiat` typed while the request was in flight must not land
/// a euro rate under a dollar label. Failure is deliberately silent —
/// a price is a nicety, and the last quote (if any) stays on screen with
/// its age rather than being replaced by an error. Returns whether the
/// fetch produced a quote so the worker can reset or back off its retry.
async fn refresh_price(shared: Arc<Mutex<Shared>>, currency: String) -> bool {
    let Ok(quote) = price::quote("xmr", &currency).await else {
        return false;
    };
    // Remembered even if the currency changed mid-flight: it is still a
    // valid public quote, and switching back paints it immediately.
    price::remember_quote(&quote);
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    if sh.fiat.as_deref() == Some(currency.as_str()) {
        sh.price = Some(quote);
    }
    true
}

/// Wait before retrying a failed quote: 15s, 30s, 60s, 120s, 240s, then
/// the normal five-minute poll. A transient error recovers quickly without
/// hammering the price API when it is rate-limiting or unreachable.
fn price_retry_wait(attempt: u32) -> Duration {
    let secs = 15u64.saturating_mul(1u64 << attempt.min(5));
    Duration::from_secs(secs.min(price::POLL_SECS))
}

/// One worker for the whole process. It re-reads the currency each round,
/// so `/set fiat` changes what is polled without stacking a second task;
/// with no currency it makes no request at all. A currency change wakes
/// it immediately instead of waiting out the current sleep, and a failure
/// retries with exponential backoff rather than waiting the full poll.
fn spawn_price_poll(ctx: &Ctx) {
    let shared = ctx.shared.clone();
    let stop = ctx.stop.clone();
    let wake = ctx.price_wake.clone();
    ctx.rt.spawn(async move {
        let mut failures: u32 = 0;
        loop {
            let wanted = shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .fiat
                .clone();
            let wait = match wanted {
                Some(currency) => {
                    if refresh_price(shared.clone(), currency).await {
                        failures = 0;
                        Duration::from_secs(price::POLL_SECS)
                    } else {
                        let w = price_retry_wait(failures);
                        failures = failures.saturating_add(1);
                        w
                    }
                }
                None => {
                    failures = 0;
                    Duration::from_secs(price::POLL_SECS)
                }
            };
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = wake.notified() => {}
                // Quitting should not wait out a five-minute sleep.
                _ = stop.wait() => return,
            }
        }
    });
}

/// How long a failed historical price request waits before the frame
/// loop tries again: one fetch covers the whole list, and a failing
/// price API must not turn into a request per frame.
const HIST_FETCH_BACKOFF: Duration = Duration::from_secs(300);

/// Keep the activity list's historical fiat prices in step with the
/// wallet: one range request per currency covering every known block
/// time. Skipped when fiat is off, when the series already covers the
/// history, or while a recent attempt covers the same range.
fn ensure_hist_prices(ctx: &Ctx, app: &App) {
    let currency = match ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .fiat
        .clone()
    {
        Some(c) => c,
        None => return,
    };
    let mut bounds: Option<(u64, u64)> = None;
    for h in &app.view.history {
        if h.pending() || h.time == 0 {
            continue;
        }
        bounds = Some(match bounds {
            Some((lo, hi)) => (lo.min(h.time), hi.max(h.time)),
            None => (h.time, h.time),
        });
    }
    let Some((min_t, max_t)) = bounds else {
        return;
    };
    // Pad by a day on each side so the nearest point is always inside
    // the range, even for a transaction mined just after midnight UTC.
    let from = (min_t / 86_400).saturating_sub(1) * 86_400;
    let to = (max_t / 86_400 + 2) * 86_400;
    let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
    if sh
        .hist_prices
        .get(&currency)
        .is_some_and(|s| s.covers(&currency, from, to))
    {
        return;
    }
    // Instant cache hit: derive from cached USD history + FX table with
    // zero network requests so switching `/fiat` repaints on the same frame.
    if let Some(cached) = price::cached_historical_series(&currency, from, to) {
        sh.hist_prices.insert(currency, Arc::new(cached));
        return;
    }
    if let Some((c, f, t, at)) = &sh.hist_fetch {
        if *c == currency {
            // One is still in flight, or a failed attempt covers this
            // same range and its backoff has not run out.
            if at.elapsed() < Duration::from_secs(30) {
                return;
            }
            if *f <= from && *t >= to && at.elapsed() < HIST_FETCH_BACKOFF {
                return;
            }
        }
    }
    sh.hist_fetch = Some((currency.clone(), from, to, Instant::now()));
    drop(sh);
    let shared = ctx.shared.clone();
    let cur = currency;
    ctx.rt.spawn(async move {
        if let Ok(points) = price::historical_series(&cur, from, to).await {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.hist_prices.insert(
                cur.clone(),
                Arc::new(price::HistSeries {
                    currency: cur,
                    from,
                    to,
                    points,
                }),
            );
        }
    });
}

/// `/fiat [code|name|off]` and `/set fiat <value>`: what the title bar
/// quotes. The moment it changes, the old quote is dropped — a rate in
/// another currency is worse than a blank, and it would sit there
/// labelled as the new one. No argument opens the list of currencies, so
/// nobody has to know a code to pick one, and nothing is chosen until
/// Enter — the file is never rewritten by a question.
fn fiat_cmd(ctx: &Ctx, app: &mut App, value: Option<&str>) {
    let Some(value) = value else {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        // An off quote opens on the currency `f` would bring back, so the
        // list starts where a choice left off rather than at the top.
        let at = sh.fiat.clone().or_else(|| sh.fiat_last.clone());
        drop(sh);
        app.open_fiat_picker(at.as_deref());
        return;
    };
    let path = fiat_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if value.eq_ignore_ascii_case("off") {
        {
            let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.fiat = None;
            sh.price = None;
        }
        let _ = std::fs::write(&path, "off");
        ctx.price_wake.notify_one();
        toast(ctx, "fiat off — no price requests");
        return;
    }
    // The price API only answers for the currencies in the table, and it
    // is what says so here: a code it does not quote would poll forever.
    let Some(currency) = price::currency(value) else {
        toast_err(
            ctx,
            "usage: /fiat <code|off> — usd, eur, gbp, jpy, chf, cad, aud, cny, …",
        );
        return;
    };
    {
        // Paint the last known quote for this currency immediately; the
        // worker refreshes it right away instead of leaving the title
        // blank for a network round trip.
        let cached = price::cached_quote(currency);
        let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.price = cached;
        sh.fiat = Some(currency.to_string());
        // Remembered even when this session later turns the quote off, so
        // the `f` key has something to come back to.
        sh.fiat_last = Some(currency.to_string());
    }
    let _ = std::fs::write(&path, currency);
    ctx.price_wake.notify_one();
    toast(ctx, quoting(currency));
}

/// `/stealth [on|off]`, and the command behind the `s` key.
///
/// A bare `/stealth` answers instead of flipping: `s` is the toggle, and a
/// command that silently reverses itself is how a screen ends up hidden
/// at the moment somebody is trying to show it.
fn stealth_cmd(ctx: &Ctx, app: &mut App, arg: Option<&str>) {
    let want = match arg.map(|a| a.trim().to_lowercase()).as_deref() {
        None | Some("") => {
            toast(
                ctx,
                if app.stealth {
                    "stealth on — amounts, balances and addresses hidden"
                } else {
                    "stealth off — s hides amounts, balances and addresses"
                },
            );
            return;
        }
        Some("on") | Some("hide") => true,
        Some("off") | Some("show") => false,
        Some(_) => {
            toast_err(ctx, "usage: /stealth [on|off]");
            return;
        }
    };
    if app.stealth == want {
        toast(
            ctx,
            if want {
                "stealth is already on"
            } else {
                "stealth is already off"
            },
        );
        return;
    }
    let msg = app.toggle_stealth();
    toast(ctx, msg);
}

/// `f`: the quote on or off, one key.
///
/// Off is this session only — the file keeps the currency, so pressing it
/// again quotes the same one and a keystroke never rewrites a preference.
/// `/fiat off` is the way to make it stick. Nothing is fetched while it is
/// off, which is the point: the request is what a price API learns.
fn toggle_fiat(ctx: &Ctx, app: &mut App) {
    let now = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .fiat
        .clone();
    match now {
        Some(_) => {
            {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.fiat = None;
                sh.price = None;
            }
            ctx.price_wake.notify_one();
            toast(ctx, "fiat off — f brings it back, /fiat off keeps it off");
        }
        None => {
            let code = lock_shared(&ctx.shared)
                .fiat_last
                .clone()
                .unwrap_or_else(|| "usd".to_string());
            fiat_cmd(ctx, app, Some(&code));
        }
    }
}

/// `fiat CAD — quoting XMR/CAD (Canadian dollar)`. The code is what the
/// title prints, so it is the one thing spelled in full; the name is how
/// someone confirms they typed the currency they meant.
fn quoting(currency: &str) -> String {
    let code = currency.to_uppercase();
    format!(
        "fiat {code} — quoting XMR/{code} ({})",
        price::name(currency)
    )
}

fn load_theme() {
    let Ok(name) = std::fs::read_to_string(theme_path()) else {
        return;
    };
    theme::set(&name);
}

/// Remember the palette for the next launch. One name, nothing else.
fn save_theme(name: &str) {
    let path = theme_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, name);
}

/// `/themes` (or `/theme` with no name) opens the picker. Every style is
/// built from `theme::palette()` at draw time, so walking the list
/// recolours the app on the next frame — nothing is cached and no restart
/// is needed. A name skips the walk for people who already know.
fn theme_cmd(ctx: &Ctx, app: &mut App, name: Option<String>) {
    match name.as_deref().map(str::trim) {
        None | Some("") | Some("all") | Some("list") => {
            app.open_theme_picker();
            toast(ctx, "themes — ↑↓ previews live, enter keeps, esc cancels");
        }
        Some(name) => match theme::set(name) {
            Some(chosen) => {
                save_theme(chosen);
                toast(ctx, format!("theme: {chosen}"));
            }
            None => toast_err(ctx, format!("no theme \"{name}\" — /theme opens the list")),
        },
    }
}

/// `p` in the fiat list: keep the highlighted currency near the top, or
/// stop keeping it there. Written out immediately: a pin that only lives
/// until the app closes is a pin nobody uses twice.
fn pin_fiat(ctx: &Ctx, app: &mut App) {
    let Some((code, pinned)) = app.toggle_fiat_favorite() else {
        return;
    };
    save_fiat_favorites(&app.fiat_favorites);
    if pinned {
        toast(ctx, format!("{code} pinned above the rest"));
    } else {
        toast(ctx, format!("{code} unpinned"));
    }
}

/// `s` / the hint button: the same list in a different order. Nothing is
/// fetched, because a sort is not a quote.
fn sort_fiat(ctx: &Ctx, app: &mut App) {
    if let Some(alpha) = app.toggle_fiat_sort() {
        toast(
            ctx,
            if alpha {
                "fiat list: code A–Z"
            } else {
                "fiat list: dollar and pins first"
            },
        );
    }
}

/// Enter in the fiat list: the highlighted currency becomes the quote.
/// The list closes first, so a failed poll cannot leave a modal open over
/// the message that explains it.
fn fiat_enter(ctx: &Ctx, app: &mut App) {
    if let Some(code) = app.take_fiat_picker() {
        fiat_cmd(ctx, app, Some(code));
    }
}

/// Enter in the picker: the previewed palette becomes the setting.
fn keep_theme(ctx: &Ctx, app: &mut App) {
    if let Some(name) = app.take_theme_picker() {
        save_theme(name);
        toast(
            ctx,
            format!("theme: {name} ({}/{})", theme::position(), theme::count()),
        );
    }
}

/// The node list: from `/nodes` or from a click on a node row. One
/// function so the two doors land in the same state.
fn open_node_list(app: &mut App) {
    app.lock_pane = Some(Pane::Node);
    app.focus = None;
    app.node_sel = 0;
}

// --- unlock -----------------------------------------------------------

/// Put the unlock card on screen in `mode`, with the caret on the first
/// field that mode needs.
fn open_unlock_form(app: &mut App, mode: tui::UnlockMode) {
    app.unlock_mode = mode;
    app.form_open = true;
    app.lock_pane = None;
    app.pane = Pane::Balance;
    app.clear_note();
    app.focus = Some(match mode {
        tui::UnlockMode::Restore => tui::Focus::USeed,
        _ => tui::Focus::UName,
    });
}

/// Put the open-wallet picker on screen, with `name` typed if given.
/// Shared by `/open` on the lock screen and while another wallet is open:
/// the form is the same either way.
fn open_wallet_picker(app: &mut App, name: Option<String>) {
    open_unlock_form(app, tui::UnlockMode::Open);
    app.refresh_wallets();
    // An explicit `/open name` wins over the highlight. A name with no
    // file stays typed so Enter can report it missing instead of opening
    // something else.
    if let Some(name) = name {
        app.u_name = name;
    }
    if let Some(i) = app.wallet_files.iter().position(|n| *n == app.u_name) {
        app.wallet_sel = i;
    }
    app.focus = Some(if app.wallet_files.is_empty() {
        tui::Focus::UName
    } else {
        tui::Focus::UPassword
    });
}

/// `/open` while a wallet is already open: drop it (saving first, the
/// same release `/close` uses) and put the picker up for another. The
/// seed gate still wins: an unbacked-up seed must not leave the screen.
fn switch_wallet(ctx: &Ctx, app: &mut App, name: Option<String>) {
    if seed_gate_holds(app) {
        toast_err(ctx, "back up the seed first — /open waits");
        return;
    }
    let old = release_wallet(ctx, true);
    app.close_wallet(old);
    open_wallet_picker(app, name);
}

/// `r` on the shelf: the old name is the argument already, so only the new
/// one is typed. The command line is the editor for it — the same
/// `/rename` handler applies the rules, then the password card confirms.
fn rename_shelf_wallet(app: &mut App) {
    let Some(name) = app.wallet_files.get(app.wallet_sel).cloned() else {
        app.note(Severity::Err, "no wallet to rename — c creates one");
        return;
    };
    app.note(Severity::Info, format!("rename {name} to…"));
    app.prompt = format!("/rename {name} ");
    app.menu_sel = 0;
}

/// `d` on the shelf: the highlight is the subject, and the password card
/// is the confirmation — the same card a typed `/rm` opens, so either way
/// the file password has to be entered before the keys are gone.
fn delete_shelf_wallet(app: &mut App) {
    let Some(name) = app.wallet_files.get(app.wallet_sel).cloned() else {
        app.note(Severity::Err, "no wallet to delete — c creates one");
        return;
    };
    wallet_delete(app, Some(name));
}

/// Why the name on the form is not available, said once so Tab and submit
/// do not word the same conflict differently.
fn say_name_taken(app: &mut App) {
    let name = app.u_name.trim().to_string();
    app.focus = Some(tui::Focus::UName);
    app.note(
        Severity::Err,
        format!("{name} already exists — /open it, or pick another name"),
    );
}

fn do_unlock(ctx: &Ctx, app: &mut App) {
    let network = nodes::network_of(app.network_idx);
    let name = app.u_name.trim().to_string();
    let pass = app.u_password.clone();
    // Asked before the password because the answer does not depend on it:
    // create and restore both write a new file, and an existing one holds
    // keys that are not this form's to replace. The branches below still
    // check, since a file can appear between this line and the write.
    if matches!(
        app.unlock_mode,
        tui::UnlockMode::Create | tui::UnlockMode::Restore
    ) && !name.is_empty()
        && default_file(&name).exists()
    {
        say_name_taken(app);
        return;
    }
    if name.is_empty() || pass.is_empty() {
        // Land where the missing piece goes instead of just saying so.
        app.focus = Some(if name.is_empty() {
            tui::Focus::UName
        } else {
            tui::Focus::UPassword
        });
        app.note(Severity::Err, "name and password required");
        return;
    }
    let file = default_file(&name);
    let mut open_msg = "wallet open".to_string();
    let res: Result<OpenWallet, String> = match app.unlock_mode {
        tui::UnlockMode::Create => {
            if file.exists() {
                Err("wallet file exists — use open mode".to_string())
            } else {
                let seed_lang = wallet::seed_language_from_code(i18n::current().code());
                let (keys, words) = match Keys::generate_mnemonic_in(seed_lang, &app.u_passphrase) {
                    Ok(pair) => pair,
                    Err(e) => return app.note(Severity::Err, e),
                };
                // The words alone would restore a different wallet, so the
                // backup screen has to say so.
                app.backup_passphrase = !app.u_passphrase.is_empty();
                // Nothing can have been paid to a wallet that did not
                // exist, so every block up to the tip is certain to be
                // empty: start at the tip instead of replaying the chain.
                // `tip == 0` means no daemon has answered yet; the wallet
                // remembers to do this at its first connect.
                let tip = ctx.shared.lock().unwrap_or_else(|e| e.into_inner()).tip;
                let mut w = OpenWallet::new_at_tip(keys, network, tip);
                open_msg = if tip > 0 {
                    format!("new wallet — scanning from tip {}", theme::num(tip + 1))
                } else {
                    "new wallet — starts at the tip once a daemon connects".to_string()
                };
                w.file = file;
                w.password = pass;
                match save(&w) {
                    Ok(()) => {
                        app.pending_backup = Some(words);
                        Ok(w)
                    }
                    Err(e) => Err(e),
                }
            }
        }
        tui::UnlockMode::Restore => {
            // Restoring into an existing name would replace that wallet's
            // cached outputs and history with a different seed's.
            if file.exists() {
                return app.note(
                    Severity::Err,
                    "wallet file exists — use open mode, or pick another name",
                );
            }
            // Auto-detect: spaces = mnemonic, colon = legacy hex pair.
            let keys = if let Some(view_hex) = app.u_seed.trim().strip_prefix("viewonly:") {
                match Keys::from_view_only_hex(view_hex) {
                    Ok(k) => k,
                    Err(e) => {
                        app.note(Severity::Err, e);
                        return;
                    }
                }
            } else if app.u_seed.contains(':') {
                // A raw key pair is already the offset spend key, so a
                // passphrase here would be silently ignored — say so.
                if !app.u_passphrase.is_empty() {
                    return app.note(
                        Severity::Err,
                        "a spend/view key pair has no passphrase — clear it to restore",
                    );
                }
                match Keys::from_pair_hex(&app.u_seed) {
                    Ok(k) => k,
                    Err(e) => return app.note(Severity::Err, e),
                }
            } else {
                match Keys::from_seed_words_with_passphrase(&app.u_seed, &app.u_passphrase) {
                    Ok(k) => k,
                    Err(e) => return app.note(Severity::Err, e),
                }
            };
            // A height, a date or a txid. Only the height is usable
            // before a daemon exists; the other two become a hint that is
            // resolved on connect, before the first block is fetched.
            let typed = app.u_height.trim().to_string();
            let mut hint = String::new();
            let restore = if typed.is_empty() {
                // What this machine already learned about the address is
                // free and exact; genesis is days of scanning.
                match wallet::indexed_restore_height(&keys.main_address(network)) {
                    Some(h) => h,
                    None => {
                        // Deliberately an error with an escape hatch: a
                        // blank field must not silently start a week-long
                        // scan. `0` means "all of it".
                        return app.note(
                            Severity::Err,
                            "no restore height — type one, a date, a txid, or 0 for all",
                        );
                    }
                }
            } else {
                match wallet::parse_restore_start(&typed) {
                    Ok(wallet::RestoreStart::Height(h)) => h,
                    Ok(wallet::RestoreStart::Hint(_)) => {
                        hint = typed;
                        0
                    }
                    Err(e) => return app.note(Severity::Err, e),
                }
            };
            open_msg = if hint.is_empty() {
                format!("wallet open — scanning from {}", theme::num(restore))
            } else {
                "wallet open — resolving restore height…".to_string()
            };
            let mut w = OpenWallet::new(keys, network, restore);
            w.scanned = restore;
            w.start_hint = hint;
            w.file = file;
            w.password = pass;
            match save(&w) {
                Ok(()) => Ok(w),
                Err(e) => Err(e),
            }
        }
        tui::UnlockMode::Open => open_locked(&file, &pass, Some(network)),
    };
    match res {
        Ok(mut w) => {
            // One-time migration of any legacy plaintext `~/.xmrtui/swaps`
            // orders into the encrypted `.xmrw` wallet file, removing the
            // plaintext file from disk.
            let legacy = swap::take_legacy_plaintext_orders();
            if !legacy.is_empty() && swap::swap_save_enabled() {
                for order in legacy {
                    swap::upsert_saved_order(&mut w.swap_history, order);
                }
                let _ = wallet::save(&w);
            }
            let swap_history = if swap::swap_save_enabled() {
                w.swap_history.clone()
            } else {
                Vec::new()
            };
            let resumed_swap = swap_history
                .iter()
                .find(|o| !o.status.done())
                .map(|o| o.to_trade());
            let addr = w.address();
            let opened = w.file.clone();
            let (daemon_url, daemon_net) = {
                let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.network = network;
                sh.wallet_identity = Some(WalletIdentity {
                    file: w.file.clone(),
                    keys: w.keys.clone(),
                    network: w.network,
                });
                sh.swap_history = swap_history.clone();
                if sh.swap_trade.is_none() {
                    sh.swap_trade = resumed_swap;
                }
                sh.wallet = Some(Arc::new(tokio::sync::Mutex::new(w)));
                sh.pending_file = Some(opened);
                sh.say(Severity::Ok, open_msg);
                (sh.daemon_url.clone(), sh.daemon_net.clone())
            };
            app.swap.history = swap_history;
            app.swap.history_open = false;
            app.swap.history_sel = 0;
            app.unlocked = true;
            app.last_input = Instant::now();
            app.view.address = addr;
            app.form_open = false;
            app.focus = None;
            app.prompt.clear();
            app.clear_note();
            zeroize::Zeroize::zeroize(&mut *app.u_password);
            zeroize::Zeroize::zeroize(&mut *app.u_passphrase);
            zeroize::Zeroize::zeroize(&mut *app.u_seed);
            // A lock drops the wallet, and the scan task reading it
            // returns rather than spin. Reconnecting the daemon is what
            // starts a fresh one — which is also what an unlock of a
            // wallet that never had a node needs, once one is typed in.
            // A typed URL wins, then a node dialled already this session,
            // then the one saved for this network — so the first unlock
            // scans without a `/connect` in between. A saved node that is
            // down is reported by the connect that tries it; nothing is
            // silently swapped for a public node the person did not pick.
            let net = app.network_name().to_lowercase();
            let typed = node_auth::adopt(app.u_daemon.trim());
            app.u_daemon = typed.clone();
            let url = if !typed.is_empty() {
                typed
            } else if !daemon_url.is_empty() && daemon_net == net {
                daemon_url
            } else {
                load_node(&net).unwrap_or_default()
            };
            let url = node_auth::adopt(&url);
            app.node_url = url.clone();
            // The last node on this network may be the local child, which
            // is not running until the start below. Dialling its port
            // first would only report "connection refused", so that start
            // is what connects it.
            let local_url = local::rpc_url(&net);
            let saved_local = !url.is_empty() && url == local_url;
            let forced = ctx.local_on_open.swap(false, Ordering::SeqCst);
            let declined = ctx
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .local_declined;
            let start_local = local_auto_plan(
                forced,
                ctx.local_off,
                app.local_auto,
                declined,
                saved_local,
                local::has_chain(&net),
            );
            if (!saved_local || !start_local) && !url.is_empty() {
                connect_daemon(ctx, app, url.clone());
            }
            // With a remote to keep, the local node starts behind it and
            // the wallet switches at tip parity; with no remote, or the
            // local one saved, it is dialled as soon as its RPC answers.
            if start_local {
                launch_local(
                    ctx,
                    app.network_name().to_string(),
                    url.is_empty() || saved_local,
                );
            }
        }
        Err(e) => app.note(Severity::Err, e),
    }
}

/// A wallet name is a file name, not a path: it becomes
/// `~/.xmrtui/wallets/<name>.xmrw`, so a separator or `..` would reach
/// outside that directory.
fn wallet_name_ok(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

/// `/rm <name>`. The name opens the confirmation card, and the card asks
/// for the file password: a wallet file is the only copy of those keys on
/// the machine, so pointing at a row and pressing Enter is too cheap a way
/// to lose it.
fn wallet_delete(app: &mut App, name: Option<String>) {
    let Some(name) = name else {
        app.note(
            Severity::Err,
            "usage: /rm <name> — or press d on the shelf to point at one",
        );
        return;
    };
    if !wallet_name_ok(&name) || !app.wallet_files.contains(&name) {
        app.note(Severity::Err, format!("no wallet named {name}"));
        return;
    }
    app.open_delete_wallet_card(name);
}

/// Enter on the wallet-file card: check the file password against the
/// encrypted file, then delete or rename it. A wrong or empty password
/// leaves the file and the card alone.
fn submit_wallet_file(app: &mut App) {
    let Some(card) = app.wallet_file_card.as_ref() else {
        return;
    };
    if card.password.is_empty() {
        app.focus = Some(tui::Focus::WalletFilePassword);
        app.note(Severity::Err, "the file password is required");
        return;
    }
    let name = card.name.clone();
    let action = card.action.clone();
    let typed = card.password.clone();
    let file = wallet::default_file(&name);
    if wallet::check_password_path(&file, &typed).is_err() {
        app.note(Severity::Err, "that is not the file password");
        return;
    }
    match action {
        WalletFileAction::Delete => match std::fs::remove_file(&file) {
            Ok(()) => {
                app.cancel_wallet_file_card();
                app.refresh_wallets();
                app.note(Severity::Ok, format!("deleted {name}"));
            }
            Err(e) => app.note(Severity::Err, format!("delete failed: {e}")),
        },
        WalletFileAction::Rename { to } => {
            let target = wallet::default_file(&to);
            // A file that appeared while the card was open is still not
            // this rename's to replace.
            if target.exists() {
                app.note(Severity::Err, format!("{to} already exists"));
                return;
            }
            match std::fs::rename(&file, &target) {
                Ok(()) => {
                    if app.u_name == name {
                        app.u_name = to.clone();
                    }
                    app.cancel_wallet_file_card();
                    app.refresh_wallets();
                    app.note(Severity::Ok, format!("renamed {name} to {to}"));
                }
                Err(e) => app.note(Severity::Err, format!("rename failed: {e}")),
            }
        }
    }
}

/// `/rename <old> <new>`. Refused while a wallet is open (see
/// `run_command`), so the file is not the one a save is aimed at. The
/// card asks for the source wallet's file password before moving it.
fn wallet_rename(app: &mut App, from: Option<String>, to: Option<String>) {
    let (Some(from), Some(to)) = (from, to) else {
        app.note(Severity::Err, "usage: /rename <old> <new>");
        return;
    };
    if !wallet_name_ok(&to) {
        app.note(Severity::Err, format!("not a wallet name: {to}"));
        return;
    }
    if !app.wallet_files.contains(&from) {
        app.note(Severity::Err, format!("no wallet named {from}"));
        return;
    }
    // A rename onto an existing file would replace its keys with no
    // prompt at all: the target has to be free.
    if app.wallet_files.contains(&to) {
        app.note(Severity::Err, format!("{to} already exists"));
        return;
    }
    app.open_rename_wallet_card(from, to);
}

/// Drop the open wallet from `Shared`: clear the cards that describe money
/// in flight, save if the wallet is free, and return its name. `forget_file`
/// also clears `pending_file` (closing to the wallet list); locking keeps
/// it for the unlock form.
fn release_wallet(ctx: &Ctx, forget_file: bool) -> Option<String> {
    let (file, wallet) = {
        let mut sh = lock_shared(&ctx.shared);
        sh.bump_gen();
        if let Some(control) = sh.miner_control.take() {
            control.stop();
        }
        sh.miner_gen += 1;
        sh.miner_running = false;
        sh.miner_workers_alive = 0;
        sh.miner_phase.clear();
        let wallet = sh.wallet.take();
        sh.wallet_identity = None;
        sh.swap_history.clear();
        sh.swap_trade = None;
        let file = sh.pending_file.clone();
        if forget_file {
            sh.pending_file = None;
        }
        // A quoted send, transient notifications, and a live swap all
        // describe wallet state in flight; none belongs on a screen that
        // no longer has the keys.
        sh.paid = None;
        sh.sent = false;
        sh.send_draft = None;
        sh.send_error = None;
        sh.resolved_openalias = None;
        sh.swap_rate = None;
        sh.swap_trade = None;
        sh.swap_msg.clear();
        sh.seed_result = None;
        sh.keys_result = None;
        sh.delete_account_result = None;
        sh.pw_change_result = None;
        (file, wallet)
    };
    // The last chance to keep what the scan applied. Not a wait: a batch
    // holds the wallet, and the scan loop's timed checkpoint covers it.
    if let Some(w) = &wallet {
        if let Ok(w) = w.try_lock() {
            let _ = save(&w);
        }
    }
    drop(wallet);
    file.as_ref()
        .and_then(|f| f.file_stem())
        .and_then(|s| s.to_str())
        .map(str::to_string)
}

/// A wallet created moments ago has its seed on screen and nowhere else.
/// Locking or closing would hide the only copy, so the gate stays until
/// the seed is written down.
fn seed_gate_holds(app: &App) -> bool {
    app.pending_backup.is_some()
}

/// Drop the wallet and put the unlock form back. The name is kept (in
/// `Shared.pending_file`) so reopening is one password away from the
/// same wallet; the password itself is not kept, because unlocking is
/// what derives the keys again.
fn lock_wallet(ctx: &Ctx, app: &mut App) {
    if !app.unlocked || seed_gate_holds(app) {
        return;
    }
    if app.clipboard_clear_at.take().is_some() {
        copy_osc52("");
    }
    let name = release_wallet(ctx, false);
    app.lock(name);
    lock_shared(&ctx.shared).say(
        Severity::Info,
        "wallet locked — enter the password to continue",
    );
}

/// Drop the wallet and return to the wallet list: the same release as
/// locking, but no unlock form is left up, so the next step can be another
/// wallet or the same one picked from the shelf.
fn close_wallet(ctx: &Ctx, app: &mut App) {
    if !app.unlocked || seed_gate_holds(app) {
        return;
    }
    if app.clipboard_clear_at.take().is_some() {
        copy_osc52("");
    }
    let name = release_wallet(ctx, true);
    app.close_wallet(name);
    lock_shared(&ctx.shared).say(Severity::Info, "wallet closed — pick a wallet or type /");
}

// --- daemon + scan -----------------------------------------------------

/// One line for the title bar. Full detail stays in the footer and
/// `/debug`; up there only the shape of the failure fits.
fn short_error(e: &str) -> String {
    let e = e.split("message:").next().unwrap_or(e);
    let e = e.trim().trim_end_matches(['.', ',']);
    // Checked before "refused": a proxy that is not listening also refuses
    // the local connection, and "connection refused" hides the real fix.
    if tor::proxy_missing(e) {
        return tor::NOT_RUNNING.to_string();
    }
    if e.contains("refused") {
        return "connection refused".to_string();
    }
    if stale_channel(e) {
        return "connection closed".to_string();
    }
    if e.contains("timed out") || e.contains("timeout") {
        return "timed out".to_string();
    }
    if e.contains("dns") || e.contains("resolve") || e.contains("Name or service") {
        return "dns failed".to_string();
    }
    theme::clip(e, 48)
}

/// A height that is not known until a daemon answers: a date or txid
/// typed at restore time, or the tip a freshly generated wallet starts
/// at. Resolved before the scan loop may start, so a pending start never
/// turns into a genesis scan; on failure the hint stays and `scan_loop`
/// keeps waiting instead of guessing.
async fn resolve_restore_hint(shared: &Arc<Mutex<Shared>>, url: &str, tip: u64) -> Option<u64> {
    let pending = shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone()?;
    let (hint, at_tip) = {
        let w = pending.lock().await;
        (w.start_hint.clone(), w.start_at_tip)
    };
    if hint.is_empty() && !at_tip {
        return None;
    }
    let mut w = pending.lock().await;
    if at_tip {
        // A wallet generated a moment ago holds nothing in a block that
        // already exists, so the first block worth scanning is the one
        // after the tip. Without a tip there is nothing to apply.
        if tip == 0 {
            return None;
        }
        let h = tip + 1;
        w.apply_start_height(h);
        let _ = save(&w);
        drop(w);
        shared.lock().unwrap_or_else(|e| e.into_inner()).say(
            Severity::Ok,
            format!("new wallet — scanning from tip {}", theme::num(tip)),
        );
        return Some(h);
    }
    match wallet::resolve_restore_start(url, &hint, tip).await {
        Ok(h) => {
            w.apply_start_height(h);
            let _ = save(&w);
            drop(w);
            shared.lock().unwrap_or_else(|e| e.into_inner()).say(
                Severity::Ok,
                format!("restore height {} ({hint})", theme::num(h)),
            );
            Some(h)
        }
        Err(e) => {
            drop(w);
            shared.lock().unwrap_or_else(|e| e.into_inner()).say(
                Severity::Err,
                format!("restore height {hint}: {e} — scanning paused"),
            );
            None
        }
    }
}

/// Adopt a daemon that has answered and restart the loops that follow it.
///
/// `/connect` and failover both end here, so "connected" means the same
/// thing either way: the same tip, the same remembered node, the same
/// generation bump that retires the old scan and heartbeat.
#[allow(clippy::too_many_arguments)]
async fn install_daemon(
    shared: &Arc<Mutex<Shared>>,
    daemon: Daemon,
    url: &str,
    network: &str,
    tip: u64,
    started: Instant,
    ok: String,
    stop: &Arc<Stop>,
) {
    let gen = {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.daemon_url = url.to_string();
        sh.daemon_net = network.to_string();
        sh.daemon = Some(daemon.clone());
        sh.set_tip(tip);
        sh.daemon_status = daemon::ConnStatus::Ready;
        sh.daemon_error.clear();
        sh.node_health.retain(|h| h.url != url);
        sh.node_health.push(tui::NodeHealth {
            url: url.to_string(),
            ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
            height: tip,
            error: String::new(),
        });
        sh.say(Severity::Ok, ok);
        sh.bump_gen()
    };
    // Only a node that answered is worth remembering: a typo in `/connect`
    // should not be dialled again on the next unlock. This is also the line
    // that remembers the local node, so the next unlock restores it instead
    // of the remote it replaced.
    save_node(network, url);
    resolve_restore_hint(shared, url, tip).await;
    let lanes = FetchLanes::connect(url, daemon, FETCH_LANES - 1).await;
    spawn_scan(shared, lanes, url, gen, stop);
    tokio::spawn(tip_heartbeat(shared.clone(), gen, stop.clone()));
}

/// Dial a daemon and keep the wallet pointed at it. Returns the URL to
/// hold in app state; callers pass a URL already through
/// [`node_auth::adopt`] so any login is stored and stripped once.
fn connect_daemon(ctx: &Ctx, app: &App, url: String) -> String {
    let shared = ctx.shared.clone();
    let stop = Arc::clone(&ctx.stop);
    // Read now, not on success: a `/network` typed while the dial is in
    // flight must not file this node under the other network.
    let network = app.network_name().to_lowercase();
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        // Dialling a remote does not stop a local node. A node is a process
        // with its own chain to sync, not a property of the wallet's
        // connection: locking the wallet, reopening it, or pointing it at a
        // remote must not throw away hours of bootstrapping. Stopping it is
        // its own action (`x` on /local).
        sh.daemon_url = url.clone();
        sh.daemon_net = network.clone();
        sh.daemon_status = daemon::ConnStatus::Connecting;
        sh.daemon_error.clear();
        sh.say(Severity::Info, format!("connecting {url}…"));
    }
    let shown = url.clone();
    ctx.rt.spawn(async move {
        // The Node pane's probe column starts with this dial: the row for
        // the node just connected must not look untested.
        let started = Instant::now();
        // An onion host becomes a loopback bridge here; `only` mode
        // refuses a clearnet host before a socket is opened. A stored
        // login is proved here too, so a 401 says what to do about it.
        match xmrtui_core::session::Session::connect_with_timeout(&shown, Duration::from_secs(30))
            .await
        {
            Ok(daemon) => {
                use monero_wallet::interface::ProvidesBlockchainMeta;
                match tokio::time::timeout(TIP_WAIT, daemon.latest_block_number()).await {
                    Ok(Ok(tip)) => {
                        install_daemon(
                            &shared,
                            daemon,
                            &shown,
                            &network,
                            tip as u64,
                            started,
                            format!("connected, tip {tip}"),
                            &stop,
                        )
                        .await;
                    }
                    Ok(Err(e)) => {
                        let mut sh = lock_shared(&shared);
                        sh.daemon_status = daemon::ConnStatus::Failed;
                        sh.daemon_error = short_error(&e.to_string());
                        sh.say(Severity::Err, format!("tip {shown}: {e}"));
                    }
                    Err(_) => {
                        let mut sh = lock_shared(&shared);
                        sh.daemon_status = daemon::ConnStatus::Failed;
                        sh.daemon_error = "timed out".to_string();
                        sh.say(Severity::Err, format!("tip {shown}: timed out"));
                    }
                }
            }
            Err(e) => {
                let mut sh = lock_shared(&shared);
                sh.daemon_status = daemon::ConnStatus::Failed;
                sh.daemon_error = short_error(&e);
                sh.say(Severity::Err, e);
            }
        }
    });
    url
}

/// Start the scan task, and watch it.
///
/// A panicking task is completely silent: the wallet keeps its balance,
/// the tip heartbeat keeps the height moving, and nothing ever scans
/// again. That looks exactly like a sync that has stalled, so say which
/// it is instead of leaving a frozen cursor to be explained.
fn spawn_scan(
    shared: &Arc<Mutex<Shared>>,
    lanes: FetchLanes,
    url: &str,
    gen: u64,
    stop: &Arc<Stop>,
) {
    let scan = tokio::spawn(scan_loop(
        shared.clone(),
        lanes,
        url.to_string(),
        gen,
        Arc::clone(stop),
    ));
    let watched = shared.clone();
    tokio::spawn(async move {
        if scan.await.is_err() {
            watched.lock().unwrap_or_else(|e| e.into_inner()).say(
                Severity::Err,
                "scan task stopped — /connect to restart syncing",
            );
        }
    });
}

async fn scan_loop(
    shared: Arc<Mutex<Shared>>,
    mut lanes: FetchLanes,
    url: String,
    gen: u64,
    stop: Arc<Stop>,
) {
    let mut since_save = 0u64;
    let mut saved_at = Instant::now();
    // Reconciliation is a few RPCs per pending row. A row in the pool is
    // expected to stay there for a while, so asking on every pass would
    // spend the node's time to learn nothing.
    let mut pending_checked = Instant::now() - Duration::from_secs(60);
    let is_current = |shared: &Arc<Mutex<Shared>>, wallet: &Arc<tokio::sync::Mutex<OpenWallet>>| {
        let sh = lock_shared(shared);
        sh.gen == gen
            && sh
                .wallet
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, wallet))
    };
    loop {
        if stop.requested() {
            return;
        }
        let wallet = {
            let sh = lock_shared(&shared);
            if sh.gen != gen {
                return; // superseded
            }
            sh.wallet.clone()
        };
        let Some(wallet) = wallet else { return };
        // Entries recorded before block times were kept have none. Fetch
        // a few per pass, without holding the wallet lock over the
        // network — `refresh_view` takes that lock every frame.
        let need = {
            let w = wallet.lock().await;
            w.heights_needing_time(wallet::TIME_BACKFILL_MAX)
        };
        if !need.is_empty() {
            let mut times = Vec::with_capacity(need.len());
            for height in need {
                if stop.requested() || !is_current(&shared, &wallet) {
                    return;
                }
                // Qualified: the unvalidated interface has a method of the
                // same name, and the validated one is the one to trust.
                match monero_wallet::interface::ProvidesBlockchain::block_by_number(
                    lanes.primary(),
                    height as usize,
                )
                .await
                {
                    Ok(block) => times.push((height, block.header.timestamp)),
                    // A node that cannot serve a block is not a reason to
                    // stop scanning; the next pass tries again.
                    Err(_) => break,
                }
            }
            if !times.is_empty() {
                if !is_current(&shared, &wallet) {
                    return;
                }
                let mut w = wallet.lock().await;
                if !is_current(&shared, &wallet) {
                    return;
                }
                if w.apply_times(&times) > 0 {
                    let _ = save(&w);
                }
            }
        }
        // Outgoing rows from an older file have the fee counted in the
        // amount. A few transactions per pass, fetched outside the lock,
        // split it back out so the history corrects itself as it syncs.
        let need_fees = {
            let w = wallet.lock().await;
            w.outgoing_needing_fee(wallet::FEE_BACKFILL_MAX)
        };
        let mut fees_repaired = 0;
        if !need_fees.is_empty() {
            if let Ok(fees) = wallet::fetch_fees(lanes.primary(), &need_fees).await {
                if !fees.is_empty() {
                    if !is_current(&shared, &wallet) {
                        return;
                    }
                    let mut w = wallet.lock().await;
                    if !is_current(&shared, &wallet) {
                        return;
                    }
                    fees_repaired = w.apply_fees(&fees);
                    if fees_repaired > 0 {
                        let _ = save(&w);
                    }
                }
            }
        }
        // Rows from an old file can name the transaction that funded the
        // spent output instead of the one that spent it. The block the row
        // was seen in is the only place the real spend appears; fetch it
        // with no lock held, then rewrite the rows.
        let need_blocks = {
            let w = wallet.lock().await;
            w.outgoing_repair_heights(wallet::OUTGOING_REPAIR_MAX)
        };
        if !need_blocks.is_empty() {
            let mut blocks = Vec::with_capacity(need_blocks.len());
            for height in need_blocks {
                if stop.requested() || !is_current(&shared, &wallet) {
                    return;
                }
                match wallet::fetch_block_spends(lanes.primary(), height).await {
                    Ok(spends) => blocks.push((height, spends)),
                    Err(_) => break,
                }
            }
            if !blocks.is_empty() {
                if !is_current(&shared, &wallet) {
                    return;
                }
                let mut w = wallet.lock().await;
                if !is_current(&shared, &wallet) {
                    return;
                }
                if w.apply_outgoing_repairs(&blocks) > 0 {
                    let _ = save(&w);
                }
            }
        }
        // A send that has not been mined and is no longer in a pool is
        // gone, not pending: remove its row and unlock inputs the chain
        // still says are unspent. Network calls happen without the lock.
        let pending = {
            let w = wallet.lock().await;
            w.pending_outgoing()
        };
        if !pending.is_empty() && pending_checked.elapsed() >= Duration::from_secs(60) {
            pending_checked = Instant::now();
            if let Ok(outcomes) = wallet::check_pending_outgoing(&url, &pending).await {
                if !is_current(&shared, &wallet) {
                    return;
                }
                let mut w = wallet.lock().await;
                if !is_current(&shared, &wallet) {
                    return;
                }
                if w.settle_pending(&outcomes) > 0 {
                    let _ = save(&w);
                }
            }
        }
        let tip = {
            let sh = lock_shared(&shared);
            if sh.gen != gen {
                return;
            }
            sh.tip
        };
        let pending = {
            let w = wallet.lock().await;
            !w.start_hint.is_empty() || w.start_at_tip
        };
        if pending {
            // A date or txid restore has no height yet and only the chain
            // can supply one. Scanning from 0 here would quietly claim the
            // whole chain, so ask (again, if connect_daemon could not) and
            // keep waiting instead of guessing.
            if resolve_restore_hint(&shared, &url, tip).await.is_none() {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                    _ = stop.wait() => return,
                }
                continue;
            }
        }
        // Fetch first, with no wallet lock held: the network is where a
        // batch spends its time, and holding the lock across it froze the
        // percentage on screen (refresh_view can only read with try_lock)
        // and made a quit wait for the whole batch. Only the CPU half,
        // `apply_batch`, takes the lock — and only for a moment.
        let plan = {
            let w = wallet.lock().await;
            next_batch(&w, tip, SCAN_BATCH)
        };
        // A quit must not wait for the network: the batch is abandoned
        // rather than applied, and the checkpoint the loop keeps makes
        // that cost at most `SAVE_EVERY`.
        let fetch_started = Instant::now();
        let fetched = tokio::select! {
            got = fetch_batch(&lanes, plan, tip) => match got {
                Ok(fetched) => fetched,
                Err(e) => {
                    if !is_current(&shared, &wallet) {
                        return;
                    }
                    let fetch_ms = fetch_started.elapsed().as_millis();
                    // A refused bulk download is not a dead node. Remember
                    // it before the rebuild, which keeps the flag, and
                    // retry at once on fresh sockets via per-block JSON.
                    // Any other failure still waits: hammering a node that
                    // just reset is how a sync gets itself banned.
                    let gave_up = wallet::bulk_gave_up(&e);
                    if gave_up {
                        lanes.abandon_bulk();
                    }
                    lanes.rebuild(&url, FETCH_LANES - 1).await;
                    {
                        let mut sh = lock_shared(&shared);
                        if sh.gen != gen {
                            return;
                        }
                        sh.scan_stats = format!(
                            "fetch failed after {fetch_ms}ms — lanes rebuilt ({})",
                            lanes.count()
                        );
                        if gave_up {
                            sh.say(
                                Severity::Info,
                                "bulk download stalled — scanning per block",
                            );
                        } else {
                            sh.say(Severity::Err, format!("scan: {e}"));
                        }
                    }
                    if !gave_up {
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                            _ = stop.wait() => return,
                        }
                    }
                    continue;
                }
            },
            _ = stop.wait() => return,
        };
        let fetch_ms = fetch_started.elapsed().as_millis();

        if !is_current(&shared, &wallet) {
            return;
        }
        let apply_started = Instant::now();
        let mut lock_ms = 0u128;
        let mut was_partial = false;
        let mut new_outputs = 0usize;
        let mut new_amount = 0u64;
        let step_from = plan.from;
        let mut step_to = plan.from;
        let mut widened = false;
        let mut complete = false;
        let mut stale = false;
        let mut failed: Option<String> = None;
        let mut remaining = fetched.blocks;
        let mut first = true;
        while first || !remaining.is_empty() {
            let take = remaining.len().min(APPLY_CHUNK);
            let had_blocks = !remaining.is_empty();
            let chunk: Vec<_> = remaining.drain(..take).collect();
            let expected_from = step_to;
            let lock_asked = Instant::now();
            let mut w = wallet.lock().await;
            lock_ms += lock_asked.elapsed().as_millis();
            if !is_current(&shared, &wallet) {
                return;
            }
            if first {
                was_partial = w.is_partial();
                first = false;
            }
            let chunk_plan = if had_blocks {
                let p = next_batch(&w, tip, take as u64);
                // The cursor moved between slices (a /rescan, or a widening
                // that rewound the scan): the blocks still in hand belong to
                // the old cursor, so drop them and plan again.
                if p.epoch != plan.epoch || p.from != expected_from {
                    stale = true;
                    break;
                }
                p
            } else {
                plan
            };
            let chunk_fetched = FetchedBatch {
                to: expected_from + take as u64,
                blocks: chunk,
            };
            match apply_batch(&mut w, chunk_plan, chunk_fetched, tip) {
                Ok(step) => {
                    new_outputs += step.new_outputs;
                    new_amount += step.new_amount;
                    step_to = step.to;
                    widened |= step.widened;
                    complete = step.complete;
                    if step.stale {
                        stale = true;
                        break;
                    }
                    if step.widened {
                        // The blocks still in hand were read without the
                        // wider subaddress keys; re-plan from the rewound
                        // cursor.
                        break;
                    }
                }
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = failed {
            {
                let mut sh = lock_shared(&shared);
                if sh.gen != gen {
                    return;
                }
                sh.say(Severity::Err, format!("scan: {e}"));
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                _ = stop.wait() => return,
            }
            continue;
        }
        if stale {
            // A /rescan moved the cursor after this batch was planned;
            // its blocks belong to the old cursor. Plan again.
            continue;
        }
        // Split by phase on purpose: a batch that is all fetch and little
        // apply is a node/latency problem, the reverse is our scanning.
        // `/debug` shows this so a slow sync can be diagnosed without
        // guessing, or a profiler.
        let apply_ms = apply_started.elapsed().as_millis();
        let blocks = step_to.saturating_sub(step_from);
        let took_ms = fetch_started.elapsed().as_millis().max(1);
        let via = if lanes.uses_bulk() {
            "bulk"
        } else {
            "per-block"
        };
        let stats = format!(
            "{blocks} blk · {via} · fetch {fetch_ms}ms · apply {apply_ms}ms · wait {lock_ms}ms · {:.0} blk/s · {} lanes",
            blocks as f64 * 1000.0 / took_ms as f64,
            lanes.count()
        );
        if step_to > step_from {
            since_save += step_to - step_from;
        }
        // A checkpoint on the clock as well as on the block count: a kill
        // or a lost terminal should cost a minute of scanning, not two
        // thousand blocks.
        let w = wallet.lock().await;
        if !is_current(&shared, &wallet) {
            return;
        }
        if since_save >= 2000 || saved_at.elapsed() >= SAVE_EVERY {
            since_save = 0;
            saved_at = Instant::now();
            if is_current(&shared, &wallet) {
                let _ = save(&w);
            }
        }
        let scanned = w.scanned;
        let (done, total) = w.scan_progress(tip);
        let partial = w.is_partial();
        drop(w);
        // The batch's blocks just became garbage. Return those pages now
        // rather than letting the arena hold them until the next batch.
        xmrtui_core::trim_heap();
        {
            let mut sh = lock_shared(&shared);
            if sh.gen != gen {
                return;
            }
            sh.scan_stats = stats;
            // A payment found after the backfill is news; the same output
            // during it is history, and announcing a restore as "you were
            // paid" would be a lie every restart.
            if new_outputs > 0 && !was_partial && !partial {
                sh.paid = Some((new_amount, Instant::now()));
            }
            if widened {
                // The batch found a payment on the edge of the scanned
                // range, so the range grew and the cursor went back: say
                // why the percentage dropped.
                sh.say(
                    Severity::Info,
                    format!(
                        "subaddress range widened — re-reading from {}",
                        theme::num(scanned)
                    ),
                );
            } else if was_partial && !partial {
                // The number stops moving here: old outputs are
                // in, and spends of them can be matched at last.
                sh.say(
                    Severity::Ok,
                    format!(
                        "backfill complete — balance final at {}",
                        theme::num(scanned)
                    ),
                );
            } else if new_outputs > 0 || step_to > step_from {
                let mut notice = match plan.phase {
                    ScanPhase::Recent => format!("scanning recent — {}", theme::num(step_to)),
                    _ => format!("scanned {}", theme::num(scanned)),
                };
                if partial && total > 0 {
                    let _ = write!(notice, " ({}% of chain)", done * 100 / total);
                }
                if new_outputs > 0 {
                    let _ = write!(notice, " (+{} outputs)", new_outputs);
                }
                sh.say(Severity::Info, notice);
            }
        }
        if complete {
            // The tip used for this batch may be old by the time the
            // wallet catches up. Re-read it before calling the wallet
            // synced: `scanned > tip` against a stale tip is exactly how
            // the screen ends up saying "up to date" with an old balance.
            match refresh_tip(&shared, gen, &mut lanes, &url).await {
                Some(t) if t > tip => continue, // scan the new blocks now
                _ => {}
            }
            // Repairing an old history is still work: keep going rather
            // than sitting out the caught-up pause between batches.
            if fees_repaired > 0 {
                continue;
            }
            // Caught up: nothing to do until a new block lands.
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                _ = stop.wait() => return,
            }
        } else if step_to <= step_from {
            // Nothing moved: the node's tip is behind the window
            // (a lagging or pruned daemon). Do not spin on it, but do
            // pick up a tip that has moved before sleeping.
            match refresh_tip(&shared, gen, &mut lanes, &url).await {
                Some(t) if t > tip => continue,
                _ => {}
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                _ = stop.wait() => return,
            }
        } else {
            // The pass that just finished held the wallet lock for its
            // scan: one draw tick of air so `refresh_view` can copy the
            // new balance before the next batch takes it again.
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(120)) => {}
                _ = stop.wait() => return,
            }
        }
    }
}

/// A node that drops an idle keep-alive channel makes the next read fail
/// with hyper's "ChannelClosed" error. The node is still up: a second
/// read opens a fresh connection, so this is retried, not reported.
fn stale_channel(e: &str) -> bool {
    let e = e.to_ascii_lowercase();
    e.contains("channelclosed") || e.contains("channel closed")
}

/// Re-read the node tip after a pass finishes.
///
/// The tip is the yardstick every "synced" claim uses, so it has to be
/// current before the UI is allowed to make one. A failure is recorded
/// on the daemon status rather than ignored: staying quiet here means
/// the screen keeps saying "up to date" for a node it can no longer
/// reach. The lane set is rebuilt so the next attempt is not stuck on
/// dead sockets, and a later successful check clears the failure.
async fn refresh_tip(
    shared: &Arc<Mutex<Shared>>,
    gen: u64,
    lanes: &mut FetchLanes,
    url: &str,
) -> Option<u64> {
    use monero_wallet::interface::ProvidesBlockchainMeta;
    let mut read = tokio::time::timeout(TIP_WAIT, lanes.primary().latest_block_number()).await;
    if let Ok(Err(e)) = &read {
        if stale_channel(&e.to_string()) {
            read = tokio::time::timeout(TIP_WAIT, lanes.primary().latest_block_number()).await;
        }
    }
    let why = match read {
        Ok(Ok(t)) => {
            let t = t as u64;
            let mut sh = lock_shared(shared);
            if sh.gen != gen {
                return None;
            }
            sh.set_tip(t);
            if sh.daemon_status == daemon::ConnStatus::Failed {
                sh.daemon_status = daemon::ConnStatus::Ready;
                sh.daemon_error.clear();
            }
            return Some(t);
        }
        Ok(Err(e)) => short_error(&e.to_string()),
        Err(_) => "tip check timed out".to_string(),
    };
    {
        let mut sh = lock_shared(shared);
        if sh.gen != gen {
            return None;
        }
        sh.daemon_status = daemon::ConnStatus::Failed;
        sh.daemon_error = why.clone();
        sh.say(Severity::Err, format!("tip check: {why}"));
    }
    lanes.rebuild(url, FETCH_LANES - 1).await;
    None
}

/// Curated-list index for a stored network name. Anything unrecognized
/// reads mainnet, matching [`nodes::for_network_idx`].
fn network_idx_of(name: &str) -> usize {
    match name.to_ascii_lowercase().as_str() {
        "stagenet" => 1,
        "testnet" => 2,
        _ => 0,
    }
}

fn same_node(a: &str, b: &str) -> bool {
    a.trim_end_matches('/')
        .eq_ignore_ascii_case(b.trim_end_matches('/'))
}

/// Whether a daemon URL points at this machine. A local node has its own
/// lifecycle and was chosen for privacy, so failover neither leaves one
/// for a public node nor replaces a remote with one.
fn loopback_url(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = match host.strip_prefix('[') {
        Some(inner) => inner.split(']').next().unwrap_or(inner),
        None => host.split(':').next().unwrap_or(host),
    };
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// The curated nodes worth trying after `dead` stopped answering, best
/// first: a node whose last probe answered (fastest first), then one never
/// measured, then one whose probe failed. `.onion` rows are skipped while
/// Tor is off, only `.onion` rows are allowed in `tor::Mode::Only`, and
/// nothing on this machine is ever a candidate.
fn failover_candidates(
    sh: &Shared,
    dead: &str,
    net: &str,
    local: &str,
    tor_mode: tor::Mode,
) -> Vec<String> {
    let idx = network_idx_of(net);
    let mut ranked: Vec<(u8, u64, String)> = nodes::for_network_idx(idx)
        .iter()
        .map(|r| r.url())
        .filter(|url| !same_node(url, dead))
        .filter(|url| !same_node(url, local) && !loopback_url(url))
        .filter(|url| match tor_mode {
            tor::Mode::Off => !tor::is_onion(url),
            tor::Mode::On => true,
            tor::Mode::Only => tor::is_onion(url),
        })
        .map(
            |url| match sh.node_health.iter().find(|h| same_node(&h.url, &url)) {
                Some(h) if h.error.is_empty() => (0, h.ms, url),
                Some(_) => (2, u64::MAX, url),
                None => (1, u64::MAX, url),
            },
        )
        .collect();
    ranked.sort_by_key(|(rank, ms, _)| (*rank, *ms));
    ranked.into_iter().map(|(_, _, url)| url).collect()
}

/// Replace a node that stopped answering with the next curated one.
///
/// Only the tip heartbeat calls this, and only once per outage: a list of
/// dead nodes must not be re-dialled every 30 seconds. The switch is
/// announced — a node change is visible, not silent.
async fn try_failover(
    shared: &Arc<Mutex<Shared>>,
    gen: u64,
    stop: &Arc<Stop>,
    dead: &str,
    net: &str,
) {
    if loopback_url(dead) {
        return;
    }
    let local = local::rpc_url(net);
    let tor_mode = tor::mode();
    let candidates = {
        let sh = lock_shared(shared);
        if sh.gen != gen || !sh.failover {
            return;
        }
        failover_candidates(&sh, dead, net, &local, tor_mode)
    };
    if candidates.is_empty() {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        if sh.gen == gen {
            sh.say(
                Severity::Err,
                format!(
                    "{dead} is down — no other {} node to try",
                    nodes::name(network_idx_of(net))
                ),
            );
        }
        return;
    }
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        if sh.gen != gen || !sh.failover {
            return;
        }
        sh.daemon_status = daemon::ConnStatus::Connecting;
        sh.say(
            Severity::Info,
            format!("{dead} is down — trying another node…"),
        );
    }
    for url in candidates.into_iter().take(FAILOVER_ATTEMPTS) {
        if stop.requested() {
            return;
        }
        let wait = if tor::is_onion(&url) {
            ONION_PROBE_WAIT
        } else {
            FAILOVER_WAIT
        };
        let started = Instant::now();
        let Ok(daemon) = xmrtui_core::session::Session::connect_with_timeout(&url, wait).await
        else {
            continue;
        };
        use monero_wallet::interface::ProvidesBlockchainMeta;
        let tip = match tokio::time::timeout(wait, daemon.latest_block_number()).await {
            Ok(Ok(tip)) => tip as u64,
            _ => continue,
        };
        {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            if sh.gen != gen {
                return;
            }
            if !sh.failover {
                sh.daemon_status = daemon::ConnStatus::Failed;
                return;
            }
        }
        install_daemon(
            shared,
            daemon,
            &url,
            net,
            tip,
            started,
            format!("failed over to {url}, tip {tip}"),
            stop,
        )
        .await;
        return;
    }
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    if sh.gen == gen {
        sh.daemon_status = daemon::ConnStatus::Failed;
        sh.say(
            Severity::Err,
            format!(
                "{dead} is down — no other {} node answered",
                nodes::name(network_idx_of(net))
            ),
        );
    }
}

/// Re-read the node's height on its own clock.
///
/// `scan_loop` refreshes the tip when it reaches the end of a pass, which
/// is the right moment to know whether new blocks exist — but that makes
/// the tip a side effect of scanning. A wallet that is caught up sleeps
/// between passes, a fetch can stall for minutes, and a scan task that
/// stops for any reason takes the height with it. A frozen tip is not
/// just a stale number: `scanned > tip` stays true against it, so the
/// screen goes on claiming to be at the chain head hours after it was.
/// This loop owns the tip instead, with its own bounded read, so the
/// footer keeps advancing whenever a node answers.
// Boxed so its `Send` is a fact at the spawn site: failover awaits
// `install_daemon`, which restarts this loop, and an opaque async fn
// makes that auto-trait check circular.
fn tip_heartbeat(
    shared: Arc<Mutex<Shared>>,
    gen: u64,
    stop: Arc<Stop>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move {
        use monero_wallet::interface::ProvidesBlockchainMeta;
        // One failover per outage: retrying the candidate list every poll
        // would hammer dead nodes behind a screen that already said why.
        let mut tried_failover = false;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(TIP_POLL) => {}
                _ = stop.wait() => return,
            }
            let daemon = {
                let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh.gen != gen || stop.requested() {
                    return; // a newer connection owns the tip now
                }
                sh.daemon.clone()
            };
            let Some(daemon) = daemon else { return };
            let mut read = tokio::time::timeout(TIP_WAIT, daemon.latest_block_number()).await;
            if let Ok(Err(e)) = &read {
                if stale_channel(&e.to_string()) {
                    read = tokio::time::timeout(TIP_WAIT, daemon.latest_block_number()).await;
                }
            }
            let failover = {
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh.gen != gen {
                    return;
                }
                let mut failover = None;
                match read {
                    Ok(Ok(t)) => {
                        sh.set_tip(t as u64);
                        if sh.daemon_status == daemon::ConnStatus::Failed {
                            sh.daemon_status = daemon::ConnStatus::Ready;
                            sh.daemon_error.clear();
                        }
                        tried_failover = false;
                    }
                    // One notice per outage, not one every 30 seconds: the title
                    // bar goes red and stays red until a read succeeds.
                    Ok(Err(e)) => {
                        let why = short_error(&e.to_string());
                        if sh.daemon_status != daemon::ConnStatus::Failed {
                            sh.say(Severity::Err, format!("tip check: {why}"));
                        }
                        sh.daemon_status = daemon::ConnStatus::Failed;
                        sh.daemon_error = why;
                        if sh.failover && !tried_failover {
                            failover = Some((sh.daemon_url.clone(), sh.daemon_net.clone()));
                        }
                        tried_failover = true;
                    }
                    Err(_) => {
                        if sh.daemon_status != daemon::ConnStatus::Failed {
                            sh.say(Severity::Err, "tip check timed out");
                        }
                        sh.daemon_status = daemon::ConnStatus::Failed;
                        sh.daemon_error = "tip check timed out".to_string();
                        if sh.failover && !tried_failover {
                            failover = Some((sh.daemon_url.clone(), sh.daemon_net.clone()));
                        }
                        tried_failover = true;
                    }
                }
                failover
            };
            if let Some((dead, net)) = failover {
                try_failover(&shared, gen, &stop, &dead, &net).await;
                // A replacement bumps the generation and owns the tip now.
                if shared.lock().unwrap_or_else(|e| e.into_inner()).gen != gen {
                    return;
                }
            }
        }
    })
}

// --- send ---------------------------------------------------------------

fn resolve_openalias_async(
    ctx: &Ctx,
    app: &mut App,
    alias: String,
    row: Option<usize>,
    network: monero_address::Network,
) {
    app.note(Severity::Info, format!("resolving OpenAlias {alias}…"));
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        match xmrtui_core::openalias::resolve(&alias).await {
            Ok(rec) => {
                if MoneroAddress::from_str(network, &rec.address).is_err() {
                    lock_shared(&shared).say(
                        Severity::Err,
                        format!("OpenAlias {alias} resolved to an address for another network"),
                    );
                    return;
                }
                let who = rec
                    .recipient_name
                    .as_deref()
                    .map(|n| format!(" ({n})"))
                    .unwrap_or_default();
                let sec = if rec.dnssec_verified {
                    " [DNSSEC]"
                } else {
                    " [no DNSSEC]"
                };
                let msg = format!("resolved {alias}{who}{sec} — press enter to review");
                let mut sh = lock_shared(&shared);
                sh.resolved_openalias = Some(ResolvedOpenAlias {
                    alias,
                    row,
                    address: rec.address,
                    msg,
                });
            }
            Err(e) => {
                lock_shared(&shared).say(Severity::Err, format!("OpenAlias: {e}"));
            }
        }
    });
}

/// Report a send quote/broadcast failure on the next frame as an in-pane
/// note as well as the footer notice. The note stays until the send form
/// changes or is retried, so a failure is never just a six-second flash
/// the scan can overwrite.
fn send_failed(shared: &Arc<Mutex<Shared>>, msg: impl Into<String>) {
    let msg = msg.into();
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    sh.send_error = Some(msg.clone());
    sh.say(Severity::Err, msg);
}

fn send_review(ctx: &Ctx, app: &mut App) {
    // A sweep is a send whose amount the wallet solves, so it shares the
    // review screen and nothing else: quoting it needs the inputs, not
    // the typed amount the send path refuses to do without.
    if app.sweeping {
        sweep_review(ctx, app);
        return;
    }
    app.clear_note();
    let (wallet, network) = {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        (sh.wallet.clone(), sh.network)
    };
    let Some(w_arc) = wallet else {
        app.note(Severity::Err, "no wallet");
        return;
    };
    if let Ok(w) = w_arc.try_lock() {
        if w.keys.is_view_only() {
            app.note(Severity::Err, "watch-only wallet — cannot spend");
            return;
        }
    }
    let source = match app.send_source() {
        Ok(s) => s,
        Err(e) => {
            app.note(Severity::Err, e);
            return;
        }
    };
    // Every row is parsed before anything is built, so a batch is either
    // wholly reviewable or refused with the row that is wrong — never
    // half-priced. Nothing here needs the wallet, so a typo is reported
    // now instead of after waiting for a scanning batch.
    let request = app.send_request();
    let mut payments: Vec<(MoneroAddress, u64)> = Vec::with_capacity(request.len());
    let mut total: u64 = 0;
    for (idx, (addr_s, amount_s)) in request.iter().enumerate() {
        let dest = match MoneroAddress::from_str(network, addr_s) {
            Ok(a) => a,
            Err(_) => {
                if xmrtui_core::openalias::looks_like_openalias(addr_s) {
                    let row = app.s_multi.then_some(idx);
                    resolve_openalias_async(ctx, app, addr_s.clone(), row, network);
                    return;
                }
                app.note(Severity::Err, "bad address (wrong network?)");
                return;
            }
        };
        // Fiat amounts (`$50`) convert at the quote the title shows;
        // the same helper the form validates with, so what previewed
        // is what is priced.
        let quote = app.send_quote_for(amount_s).cloned();
        let amount = match tui::App::parse_send_amount(amount_s, quote.as_ref()) {
            Ok(a) if a > 0 => a,
            Err(e) => {
                app.note(Severity::Err, format!("bad amount: {e}"));
                return;
            }
            _ => {
                app.note(Severity::Err, "bad amount");
                return;
            }
        };
        payments.push((dest, amount));
        total = total.saturating_add(amount);
    }
    if payments.is_empty() {
        app.note(Severity::Err, "no recipients");
        return;
    }
    // The fee is not arithmetic — it is the weight of a real build times
    // the node's rate for the chosen priority, and building needs decoys
    // over the network. So the review is quoted in the worker and the
    // confirm screen shows it when it arrives; nothing is signed until
    // Enter is pressed again.
    let priority = app.fee_level;
    // The coins picked on `/outputs` fund exactly this quote. Empty means
    // the send picks for itself, which is the normal case.
    let picked = app.picked_key_images();
    // The footer, not the pane note: the note has no one to clear it if
    // the quote fails, and a stale "quoting…" under the fields would read
    // as work still in progress.
    lock_shared(&ctx.shared).say(Severity::Info, "quoting the fee…");
    app.focus = None;
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let (wallet, daemon, tip) = {
            let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            (sh.wallet.clone(), sh.daemon.clone(), sh.tip)
        };
        let (Some(wallet), Some(daemon)) = (wallet, daemon) else {
            send_failed(&shared, "no wallet/daemon");
            return;
        };
        // The scan holds this lock only while it applies a batch, never
        // across the fetch, so a send that lands during one waits for the
        // batch instead of failing with a busy wallet the user has no way
        // to clear.
        let w = wallet.lock().await;
        // Signing against a provisional balance picks an input set that
        // can miss an old output entirely: the broadcast fails, or the
        // change reads wrong afterwards. Refuse until the backfill joins
        // up.
        if w.is_partial() {
            send_failed(
                &shared,
                "still backfilling history — balance is provisional, retry when synced",
            );
            return;
        }
        if let Err(e) = w.validate_send_source(source) {
            send_failed(&shared, e);
            return;
        }
        let own = w.address();
        let own_source = source.address().and_then(|i| w.address_for(Some(i)));
        if payments.iter().any(|(a, _)| {
            let s = a.to_string();
            s == own || own_source.as_deref() == Some(s.as_str())
        }) {
            send_failed(&shared, "refusing self-send (change handles that)");
            return;
        }
        let cands: Vec<u64> = if picked.is_empty() {
            w.outputs
                .iter()
                .filter(|o| {
                    !o.spent
                        && source.matches_tag(o.subaddress_tag())
                        && !w.is_frozen(&o.key_image)
                        && o.seen_height + wallet::UNLOCK_WINDOW <= tip
                })
                .map(|o| o.amount)
                .collect()
        } else {
            // Resolve the picks now so a stale one is reported before a
            // build, not as a confusing sign error.
            match wallet::picked_indexes(&w, &picked, tip) {
                Ok(idxs) => {
                    if idxs
                        .iter()
                        .any(|&i| !source.matches_tag(w.outputs[i].subaddress_tag()))
                    {
                        send_failed(
                            &shared,
                            format!(
                                "a picked output is not on {} — pick coins on that address or clear the source",
                                source.label()
                            ),
                        );
                        return;
                    }
                    idxs.iter().map(|&i| w.outputs[i].amount).collect()
                }
                Err(e) => {
                    send_failed(&shared, e);
                    return;
                }
            }
        };
        if cands.is_empty() {
            let msg = if source == wallet::SendSource::Aggregate {
                "no unlocked outputs (10-block lock, or all frozen)".to_string()
            } else {
                format!(
                    "no unlocked outputs on {} (10-block lock, or all frozen)",
                    source.label()
                )
            };
            send_failed(&shared, msg);
            return;
        }
        // The build may use every unlocked output, not just the first
        // two, so the quick balance check sums them all.
        let inputs_sum: u64 = cands.iter().sum();
        if inputs_sum <= total {
            send_failed(
                &shared,
                if picked.is_empty() {
                    "amount exceeds unlocked balance"
                } else {
                    "the picked outputs cannot cover this amount"
                },
            );
            return;
        }
        let quote = draft_send_from(
            &daemon,
            &w,
            &payments,
            tip,
            priority.priority(),
            (!picked.is_empty()).then_some(picked.as_slice()),
            source,
        )
        .await;
        drop(w);
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        match quote {
            Ok(draft) => {
                let q = draft.estimate;
                sh.send_draft = Some((
                    tui::SendConfirm {
                        request,
                        recipients: payments.iter().map(|(a, n)| (a.to_string(), *n)).collect(),
                        total: q.total,
                        inputs_sum: q.inputs_sum,
                        n_inputs: q.n_inputs,
                        fee: q.fee,
                        change: q.change,
                        priority,
                        sweep: false,
                        sweep_tx: None,
                        sweep_below: None,
                        picked_inputs: picked.len(),
                        source,
                    },
                    draft,
                ))
            }
            Err(e) => {
                let msg = format!("cannot quote a fee: {e}");
                sh.send_error = Some(msg.clone());
                sh.say(Severity::Err, msg);
            }
        }
    });
}

/// Price a sweep: every unlocked output (or every output at or below the
/// bound) to one address, with no change. The only input is the
/// destination, so this is a much shorter path than [`send_review`].
fn sweep_review(ctx: &Ctx, app: &mut App) {
    app.clear_note();
    let (wallet, network) = {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        (sh.wallet.clone(), sh.network)
    };
    let Some(w_arc) = wallet else {
        app.note(Severity::Err, "no wallet");
        return;
    };
    if let Ok(w) = w_arc.try_lock() {
        if w.keys.is_view_only() {
            app.note(Severity::Err, "watch-only wallet — cannot spend");
            return;
        }
    }
    let source = match app.send_source() {
        Ok(s) => s,
        Err(e) => {
            app.note(Severity::Err, e);
            return;
        }
    };
    let sweep_tx = app.sweep_tx;
    let dest_s = app.s_addr.trim().to_string();
    let dest = match MoneroAddress::from_str(network, &dest_s) {
        Ok(a) => a,
        Err(_) => {
            if xmrtui_core::openalias::looks_like_openalias(&dest_s) {
                resolve_openalias_async(ctx, app, dest_s, None, network);
                return;
            }
            app.note(Severity::Err, "bad address (wrong network?)");
            return;
        }
    };
    let request = app.send_request();
    let priority = app.fee_level;
    let below = app.sweep_below;
    lock_shared(&ctx.shared).say(Severity::Info, "pricing the sweep…");
    app.focus = None;
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let (wallet, daemon, tip) = {
            let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            (sh.wallet.clone(), sh.daemon.clone(), sh.tip)
        };
        let (Some(wallet), Some(daemon)) = (wallet, daemon) else {
            send_failed(&shared, "no wallet/daemon");
            return;
        };
        // Wait for a scanning batch rather than calling the wallet busy:
        // the lock is only held while a batch is applied.
        let w = wallet.lock().await;
        if let Err(e) = w.validate_send_source(source) {
            send_failed(&shared, e);
            return;
        }
        // Sweeping to yourself pays a fee to move coins between your own
        // outputs; the change address already does that for free.
        let dest_str = dest.to_string();
        let own_source = source.address().and_then(|i| w.address_for(Some(i)));
        if dest_str == w.address() || own_source.as_deref() == Some(dest_str.as_str()) {
            send_failed(&shared, "refusing to sweep to this wallet's address");
            return;
        }
        if w.is_partial() {
            send_failed(
                &shared,
                "still backfilling history — a sweep now could miss an old output",
            );
            return;
        }
        let quote = match sweep_tx {
            Some(tx) => {
                wallet::draft_sweep_tx_from(
                    &daemon,
                    &w,
                    dest,
                    &tx,
                    tip,
                    priority.priority(),
                    source,
                )
                .await
            }
            None => {
                wallet::draft_sweep_from(&daemon, &w, dest, tip, priority.priority(), below, source)
                    .await
            }
        };
        drop(w);
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        match quote {
            Ok(draft) => {
                let q = draft.estimate;
                sh.send_draft = Some((
                    tui::SendConfirm {
                        request,
                        recipients: vec![(dest.to_string(), q.total)],
                        total: q.total,
                        inputs_sum: q.inputs_sum,
                        n_inputs: q.n_inputs,
                        fee: q.fee,
                        change: q.change,
                        priority,
                        sweep: true,
                        sweep_tx: sweep_tx.map(hex::encode),
                        sweep_below: below,
                        picked_inputs: 0,
                        source,
                    },
                    draft,
                ));
            }
            Err(e) => {
                let msg = format!("cannot price the sweep: {e}");
                sh.send_error = Some(msg.clone());
                sh.say(Severity::Err, msg);
            }
        }
    });
}

fn send_broadcast(ctx: &Ctx, app: &mut App) {
    if app.send_confirm.is_none() {
        return;
    }
    if app.s_password.is_empty() {
        app.focus = Some(tui::Focus::SPassword);
        app.note(Severity::Err, "the wallet password is required");
        return;
    }
    let typed = app.s_password.clone();
    zeroize::Zeroize::zeroize(&mut *app.s_password);
    let (wallet_arc, identity, network) = {
        let sh = lock_shared(&ctx.shared);
        (sh.wallet.clone(), sh.wallet_identity.clone(), sh.network)
    };
    let Some(wallet_arc) = wallet_arc else {
        app.note(Severity::Err, "no wallet");
        return;
    };
    app.focus = None;
    let c = match app.send_confirm.take() {
        Some(c) => c,
        None => return,
    };
    // The reviewed build, if it is still here. Enter signs exactly what
    // the screen priced; without it (a review that predates the draft),
    // the send is built again at the confirmed priority.
    let prebuilt = app.send_prebuilt.take();
    let shared = ctx.shared.clone();
    let payments: Vec<(MoneroAddress, u64)> = c
        .recipients
        .iter()
        .filter_map(|(a, n)| MoneroAddress::from_str(network, a).ok().map(|p| (p, *n)))
        .collect();
    if payments.len() != c.recipients.len() {
        app.note(
            Severity::Err,
            "a recipient address could not be parsed — review the send again",
        );
        return;
    }
    // A sweep cannot be re-derived from the confirm screen: the amount
    // was solved from the inputs and a fresh build would produce a
    // different transaction with change. Sign the reviewed build or
    // send the user back to price it again.
    if c.sweep && prebuilt.is_none() {
        toast_err(
            ctx,
            "sweep quote expired — press enter on the form to price it again",
        );
        return;
    }
    app.note(Severity::Info, "verifying password + broadcasting…");
    ctx.rt.spawn(async move {
        let file = match identity {
            Some(id) => id.file,
            None => wallet_arc.lock().await.file.clone(),
        };
        let pw_ok = tokio::task::spawn_blocking(move || wallet::check_password_path(&file, &typed))
            .await
            .is_ok_and(|r| r.is_ok());
        if !pw_ok {
            let mut sh = lock_shared(&shared);
            if let Some(draft) = prebuilt {
                sh.send_draft = Some((c, draft));
            }
            sh.send_error = Some("wrong wallet password".to_string());
            sh.say(Severity::Err, "wrong wallet password");
            return;
        }
        let (wallet, daemon, tip) = {
            let sh = lock_shared(&shared);
            (sh.wallet.clone(), sh.daemon.clone(), sh.tip)
        };
        let (Some(wallet), Some(daemon)) = (wallet, daemon) else {
            send_failed(&shared, "no wallet/daemon");
            return;
        };
        if !Arc::ptr_eq(&wallet, &wallet_arc) {
            send_failed(&shared, "wallet changed — review the send again");
            return;
        }
        let mut w = wallet.lock().await;
        let sent = match prebuilt {
            Some(draft) => wallet::send_draft(&daemon, &mut w, draft, &payments).await,
            None => {
                build_and_send_from(
                    &daemon,
                    &mut w,
                    &payments,
                    tip,
                    c.priority.priority(),
                    c.source,
                )
                .await
            }
        };
        match sent {
            Ok(res) => {
                let _ = save(&w);
                // The confirmed quote and the paid fee are reported
                // separately on purpose: they should agree, and if a new
                // block moved the tip between the two they may not —
                // saying both is what makes that visible.
                let quoted = if res.fee == c.fee {
                    String::new()
                } else {
                    format!(" (quoted {})", wallet::format_xmr(c.fee))
                };
                shared.lock().unwrap_or_else(|e| e.into_inner()).say(
                    Severity::Ok,
                    format!(
                        "{} {} to {} · fee {}{} · {} inputs of {} · tx {}",
                        if c.sweep { "swept" } else { "sent" },
                        wallet::format_xmr(c.total),
                        match c.recipients.len() {
                            1 => c.recipients[0].0.clone(),
                            n => format!("{n} recipients"),
                        },
                        wallet::format_xmr(res.fee),
                        quoted,
                        res.n_inputs,
                        wallet::format_xmr(res.inputs_sum),
                        hex::encode(res.tx_hash)
                    ),
                );
                // The tick belongs to the broadcast, not to a later block:
                // this is the moment the money actually left.
                shared.lock().unwrap_or_else(|e| e.into_inner()).sent = true;
            }
            Err(e) => send_failed(&shared, format!("send failed: {e}")),
        }
    });
}

/// `/rescan <height|date>`: move the scan cursor back and read from there.
/// Existing outputs are kept (ingest de-duplicates), so this can only
/// find more, never lose a balance.
///
/// A date is resolved to a height over the daemon (`YYYY-MM-DD`, UTC), the
/// same lookup a restore uses. It backs off one day so a transaction on
/// the local Nov 28 is found whatever the machine's offset is: the cost
/// is a few thousand extra blocks, the cost of missing the block is the
/// payment this command exists to recover.
fn rescan(ctx: &Ctx, arg: Option<String>) {
    let Some(raw) = arg else {
        toast_err(ctx, "usage: /rescan <height|YYYY-MM-DD>");
        return;
    };
    // Copy-pasted heights come with separators.
    let cleaned = raw.replace(['_', ',', ' '], "");
    if let Ok(height) = cleaned.parse::<u64>() {
        rescan_height(ctx, height);
        return;
    }
    let Some(ts) = wallet::date_to_unix(raw.trim()) else {
        toast_err(ctx, format!("not a block height or date: {raw}"));
        return;
    };
    rescan_date(ctx, raw.trim().to_string(), ts);
}

/// The numeric path: range-check against the tip, then move the cursor.
fn rescan_height(ctx: &Ctx, height: u64) {
    let (wallet, tip) = {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        (sh.wallet.clone(), sh.tip)
    };
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    if tip > 0 && height > tip {
        toast_err(
            ctx,
            format!(
                "height {height} is past the tip ({}) — nothing to scan",
                theme::num(tip)
            ),
        );
        return;
    }
    let Ok(mut w) = wallet.try_lock() else {
        toast_err(ctx, "wallet busy scanning — try again");
        return;
    };
    w.rescan_from(height);
    match save(&w) {
        Ok(()) => toast(
            ctx,
            format!(
                "rescanning from {} — balance updates as blocks come in",
                theme::num(height)
            ),
        ),
        Err(e) => toast_err(ctx, format!("rescan set, but save failed: {e}")),
    }
}

/// The date path: one binary search over block headers, then the same
/// cursor move. Runs off the UI thread because the search is ~20 requests.
fn rescan_date(ctx: &Ctx, date: String, ts: u64) {
    let (url, tip) = {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        (sh.daemon_url.clone(), sh.tip)
    };
    if ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .is_none()
    {
        toast_err(ctx, "open a wallet first");
        return;
    }
    if url.is_empty() || tip == 0 {
        toast_err(
            ctx,
            "connect a daemon first — a date is resolved from block times",
        );
        return;
    }
    toast(ctx, format!("{date}: looking up the block height…"));
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let found = wallet::height_for_timestamp(&url, tip, ts.saturating_sub(86_400)).await;
        // Read the wallet out before the let-else: a guard held in the
        // scrutinee would still be alive in the else block, and locking
        // the same mutex there would deadlock this task.
        let wallet = shared.lock().unwrap_or_else(|e| e.into_inner()).wallet.clone();
        let Some(wallet) = wallet else {
            // Locked while the search ran: the height is useless now, and
            // saying so beats moving a cursor nobody owns.
            lock_shared(&shared).say(
                Severity::Err,
                format!("{date}: wallet locked, rescan skipped"),
            );
            return;
        };
        match found {
            Ok(height) => {
                let mut w = wallet.lock().await;
                w.rescan_from(height);
                let saved = save(&w);
                drop(w);
                let mut sh = lock_shared(&shared);
                match saved {
                    Ok(()) => sh.say(
                        Severity::Info,
                        format!(
                            "rescanning {date} from {} (a day of margin) — balance updates as blocks come in",
                            theme::num(height)
                        ),
                    ),
                    Err(e) => sh.say(
                        Severity::Err,
                        format!("rescan set, but save failed: {e}"),
                    ),
                }
            }
            Err(e) => lock_shared(&shared).say(Severity::Err, format!("{date}: {e}")),
        }
    });
}

/// Hand out the next subaddress and show it on the receive pane.
///
/// Nothing is derived twice or sent anywhere: the address is a function of
/// the wallet's keys, so naming the index is what creates it. The cursor
/// is saved at once — a payer told `0/3` has to be told the same thing
/// tomorrow, and the next payer must not get it.
fn issue_subaddress(ctx: &Ctx, app: &mut App, stay: bool) {
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    let Ok(mut w) = wallet.try_lock() else {
        toast_err(ctx, "wallet busy scanning — try again");
        return;
    };
    let before = w.subaddress_lookahead;
    let (account, minor) = w.new_subaddress();
    let widened = w.subaddress_lookahead != before;
    let addr = w.address_for(Some((account, minor))).unwrap_or_default();
    let label = wallet::sub_label(Some((account, minor)));
    let msg = match save(&w) {
        Ok(()) if widened => {
            format!("{label} ready — re-reading the chain for the wider range")
        }
        Ok(()) => format!("{label} ready to receive"),
        Err(e) => format!("{label} ready, but saving failed: {e}"),
    };
    app.receive_index = Some(minor);
    app.view.issued = w.issued_subaddresses();
    app.view.known = app.view.known.max(minor);
    app.view.receive_address = addr;
    drop(w);
    if stay {
        // Issued from the swap pane: the field already borrows the
        // receive pane's selection, so the new address appears there. A
        // typed address would hide it, so it makes way for the choice.
        app.swap.payout_addr.clear();
    } else {
        app.set_pane(Pane::Receive);
    }
    toast(ctx, msg);
}

/// `r` on the receive pane, `^R` in a swap: open the prompt with the
/// command typed, ready for the name.
///
/// Both surfaces name whichever address is selected, so the command line
/// is the one place the text is entered. A field has to give the keys
/// back, or the name would be typed into the payout address.
fn name_subaddress_prompt(ctx: &Ctx, app: &mut App) {
    let shown = app.receive_shown();
    if shown == 0 {
        toast_err(
            ctx,
            if app.view.known == 0 {
                "no subaddress yet — n hands one out"
            } else {
                "the main address takes no name — ↓ to a subaddress first"
            },
        );
        return;
    }
    let current = app.view.labels.get(&(0, shown)).cloned();
    app.begin_name(shown, current.as_deref());
}

/// `~/.xmrtui/exports`: where a bare `/export` puts the file. Not the
/// wallet directory — an export is a copy, and keeping it beside the
/// encrypted store invites treating it as a backup.
fn exports_dir() -> std::path::PathBuf {
    xmrtui_core::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".xmrtui")
        .join("exports")
}

/// A path typed on the command line: strip one pair of surrounding
/// quotes (a path with spaces is usually pasted quoted) and expand a
/// leading `~/`, which no shell here would do.
fn expand_path(raw: &str) -> std::path::PathBuf {
    let mut s = raw.trim();
    for q in ['"', '\''] {
        if s.len() >= 2 && s.starts_with(q) && s.ends_with(q) {
            s = &s[1..s.len() - 1];
            break;
        }
    }
    if s == "~" {
        return xmrtui_core::home_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
    }
    if let Some(rest) = s.strip_prefix("~/") {
        return xmrtui_core::home_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join(rest);
    }
    std::path::PathBuf::from(s)
}

/// `/export [path]`: the activity list as CSV, 0600. A bare `/export`
/// names the file after the wall-clock second so two exports never
/// collide, and an existing path is refused instead of overwritten — an
/// accounting export is evidence, not scratch space.
fn export_csv_cmd(ctx: &Ctx, path: Option<String>) {
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    // Build the text under the wallet lock and write it outside: the
    // file system is not allowed to stall a scan.
    let csv = {
        let Ok(w) = wallet.try_lock() else {
            toast_err(ctx, "wallet busy scanning — try again");
            return;
        };
        wallet::export_csv(&w)
    };
    let path = match path {
        Some(p) => expand_path(&p),
        None => exports_dir().join(format!("history-{}.csv", unix_now())),
    };
    if let Some(dir) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            toast_err(ctx, format!("export: {}: {e}", dir.display()));
            return;
        }
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let written = opts
        .open(&path)
        .and_then(|mut f| f.write_all(csv.as_bytes()));
    match written {
        Ok(()) => toast(
            ctx,
            format!(
                "exported {} rows · {}",
                csv.lines().count().saturating_sub(1),
                path.display()
            ),
        ),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            toast_err(ctx, format!("export: {} already exists", path.display()))
        }
        Err(e) => toast_err(ctx, format!("export: {}: {e}", path.display())),
    }
}

/// `/backup [path]`: an explicit copy of the encrypted wallet file.
///
/// The file *is* the backup — keys, history and labels are all inside it,
/// sealed under the wallet password — so a backup is a byte-for-byte copy
/// made after a save. The copy is created fresh (`0600`) instead of
/// overwriting anything, and a bare `/backup` writes
/// `~/.xmrtui/exports/<name>-<unix>.xmrw`. Restoring is copying the file
/// back into `~/.xmrtui/wallets/` under a new name and opening it.
fn backup_wallet_cmd(ctx: &Ctx, path: Option<String>) {
    match backup_wallet(ctx, path) {
        Ok(msg) => toast(ctx, msg),
        Err(e) => toast_err(ctx, e),
    }
}

/// The work behind `/backup`, split out so the keys card can show the
/// outcome inside the card instead of in the footer it covers.
fn backup_wallet(ctx: &Ctx, path: Option<String>) -> Result<String, String> {
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        return Err("open a wallet first".to_string());
    };
    // The copy has to include the latest scan and history, so save first.
    let src = {
        let Ok(w) = wallet.try_lock() else {
            return Err("wallet busy scanning — try again".to_string());
        };
        if w.file.as_os_str().is_empty() {
            return Err("no wallet file set".to_string());
        }
        save(&w)?;
        w.file.clone()
    };
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "wallet".to_string());
    let dest = match path {
        Some(p) => expand_path(&p),
        None => exports_dir().join(format!("{stem}-{}.xmrw", unix_now())),
    };
    if dest == src {
        return Err("backup: that is the wallet file itself".to_string());
    }
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("backup: {}: {e}", dir.display()))?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let written = opts.open(&dest).and_then(|mut out| {
        let mut input = std::fs::File::open(&src)?;
        std::io::copy(&mut input, &mut out).map(|_| ())
    });
    match written {
        Ok(()) => Ok(format!(
            "backed up the encrypted wallet · {}",
            dest.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(format!("backup: {} already exists", dest.display()))
        }
        Err(e) => Err(format!("backup: {}: {e}", dest.display())),
    }
}

/// `/key-images export|import`: move the key images a watch-only wallet
/// cannot derive from the spending wallet. The file is encrypted under the
/// view key, so only a wallet with the same view key can read it.
fn key_images_cmd(ctx: &Ctx, action: Option<String>, path: Option<String>) {
    match action.as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("export") => export_key_images_cmd(ctx, path),
        Some("import") => import_key_images_cmd(ctx, path),
        _ => toast_err(
            ctx,
            "usage: /key-images export [path] | /key-images import <path>",
        ),
    }
}

/// `/key-images export [path]`: the spending wallet's images, 0600, never
/// overwriting an existing path. A bare command writes
/// `~/.xmrtui/exports/key-images-<unix>.keyimages`.
fn export_key_images_cmd(ctx: &Ctx, path: Option<String>) {
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    let (data, count) = {
        let Ok(w) = wallet.try_lock() else {
            toast_err(ctx, "wallet busy scanning — try again");
            return;
        };
        let count = w.outputs.len();
        match wallet::export_key_images(&w) {
            Ok(data) => (data, count),
            Err(e) => {
                toast_err(ctx, e);
                return;
            }
        }
    };
    let path = match path {
        Some(p) => expand_path(&p),
        None => exports_dir().join(format!("key-images-{}.keyimages", unix_now())),
    };
    if let Some(dir) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            toast_err(ctx, format!("key images: {}: {e}", dir.display()));
            return;
        }
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    match opts.open(&path).and_then(|mut f| f.write_all(&data)) {
        Ok(()) => toast(
            ctx,
            format!("exported {count} key images · {}", path.display()),
        ),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => toast_err(
            ctx,
            format!("key images: {} already exists", path.display()),
        ),
        Err(e) => toast_err(ctx, format!("key images: {}: {e}", path.display())),
    }
}

/// `/key-images import <path>`: decrypt the file, ask the daemon which
/// images are spent, and apply the answer. The network call runs outside
/// the wallet lock so a scan batch is not held up by it.
fn import_key_images_cmd(ctx: &Ctx, path: Option<String>) {
    let Some(raw) = path else {
        toast_err(ctx, "usage: /key-images import <path>");
        return;
    };
    let path = expand_path(&raw);
    let (wallet, daemon_url, connected) = {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        (
            sh.wallet.clone(),
            sh.daemon_url.clone(),
            sh.daemon.is_some(),
        )
    };
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    if !connected {
        toast_err(
            ctx,
            "connect a node first — importing key images asks which are spent",
        );
        return;
    }
    ctx.shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .say(Severity::Info, "importing key images…");
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let result = async {
            let data =
                std::fs::read(&path).map_err(|e| format!("key images: {}: {e}", path.display()))?;
            let records = {
                let w = wallet.lock().await;
                wallet::decode_key_images(&w, &data)?
            };
            let status = wallet::fetch_key_images_status(&daemon_url, &records).await?;
            let mut w = wallet.lock().await;
            let report = wallet::apply_key_images(&mut w, &records, &status)?;
            let save_error = wallet::save(&w).err();
            let mut msg = format!(
                "key images: {} matched ({} spent, {} unspent, {} XMR)",
                report.matched,
                report.spent,
                report.unspent,
                wallet::format_xmr_short(report.unspent_amount)
            );
            if report.unmatched > 0 {
                msg.push_str(&format!(", {} not in this wallet", report.unmatched));
            }
            if let Some(e) = save_error {
                return Err(format!("{msg}, but the wallet was not saved: {e}"));
            }
            Ok::<String, String>(msg)
        }
        .await;
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        match result {
            Ok(msg) => sh.say(Severity::Ok, msg),
            Err(e) => sh.say(Severity::Err, e),
        }
    });
}

/// `/find [text]`: narrow the activity list to rows whose columns or note
/// contain the text. A bare `/find` clears it, and so does the first esc
/// on the dashboard.
fn find_history(ctx: &Ctx, app: &mut App, text: &str) {
    let q = text.trim();
    // Filtering is an activity-list gesture wherever it is typed from:
    // landing on the pane it filters beats saying "look at the dashboard".
    app.set_pane(Pane::Balance);
    if q.is_empty() {
        app.hist_filter = None;
        toast(ctx, "filter cleared");
        return;
    }
    app.hist_filter = Some(q.to_string());
    app.hist_sel = 0;
    toast(ctx, format!("filter: {} · esc clears", theme::clip(q, 24)));
}

/// `/contact [add <name> <address> | rm <name> | list]`.
///
/// The name is every word before the address, so `alice smith` is one
/// contact rather than a name and a destination. Bare `/contact` opens
/// the picker, which is also `^O` from the send and receive panes.
fn contact_cmd(ctx: &Ctx, app: &mut App, rest: &str) {
    let network = nodes::network_of(app.network_idx);
    let rest = rest.trim();
    let mut words = rest.split_whitespace();
    match words.next() {
        None | Some("list") => app.open_contact_picker(),
        Some("add") => {
            let body = rest["add".len()..].trim();
            let Some((name, address)) = body.rsplit_once(char::is_whitespace) else {
                toast_err(ctx, "usage: /contact add <name> <address>");
                return;
            };
            match contacts::add(network, name.trim(), address.trim()) {
                Ok(c) => {
                    app.reload_contacts();
                    let fp = address_fingerprint(&c.address).unwrap_or_default();
                    toast(
                        ctx,
                        format!("{} saved · {fp}", theme::clip(&c.name, contacts::NAME_MAX)),
                    );
                }
                Err(e) => toast_err(ctx, e),
            }
        }
        Some(k @ ("rm" | "remove" | "delete")) => {
            let name = rest[k.len()..].trim();
            match contacts::remove(network, name) {
                Ok(c) => {
                    app.reload_contacts();
                    toast(ctx, format!("{} removed", theme::clip(&c.name, 40)));
                }
                Err(e) => toast_err(ctx, e),
            }
        }
        Some(_) => toast_err(
            ctx,
            "usage: /contact [list | add <name> <address> | rm <name>]",
        ),
    }
}

/// Enter in the contact picker: the address is copied, and on the send
/// pane it also becomes the destination. A contact is a payee, so that is
/// the field the choice belongs in; anywhere else copying is the only
/// honest use of someone else's address.
fn contact_enter(ctx: &Ctx, app: &mut App) {
    let Some(c) = app.take_contact_picker() else {
        toast_err(ctx, "no contacts yet — /contact add <name> <address>");
        return;
    };
    copy_osc52(&c.address);
    let fp = address_fingerprint(&c.address).unwrap_or_default();
    if app.pane == Pane::Send {
        if app.s_multi {
            let row = app.s_row.min(app.s_rows.len().saturating_sub(1));
            app.s_rows[row].addr = c.address;
        } else {
            app.s_addr = c.address;
        }
        // A quote was built from the previous destination.
        app.send_confirm = None;
        app.send_prebuilt = None;
        app.focus = Some(tui::Focus::SAddr);
        toast(ctx, format!("{} → to · {fp}", theme::clip(&c.name, 24)));
    } else {
        toast(ctx, format!("copied {} · {fp}", theme::clip(&c.name, 24)));
    }
}

/// Enter in the new-contact form: save name → address for this network.
/// A bad address leaves the form open on the address field so it can be
/// fixed rather than retyped; the list behind it is reloaded on success.
fn submit_contact_add(ctx: &Ctx, app: &mut App) {
    let network = nodes::network_of(app.network_idx);
    let (name, addr) = {
        let Some(form) = app.contact_add.as_ref() else {
            return;
        };
        (form.name.trim().to_string(), form.addr.trim().to_string())
    };
    if name.is_empty() {
        app.focus = Some(tui::Focus::ContactName);
        toast_err(ctx, "enter a name for the contact");
        return;
    }
    match contacts::add(network, &name, &addr) {
        Ok(c) => {
            app.cancel_contact_add();
            app.reload_contacts();
            let fp = address_fingerprint(&c.address).unwrap_or_default();
            toast(
                ctx,
                format!("{} saved · {fp}", theme::clip(&c.name, contacts::NAME_MAX)),
            );
        }
        Err(e) => {
            app.focus = Some(tui::Focus::ContactAddr);
            toast_err(ctx, e);
        }
    }
}

/// `/note [text]`: a memo on the selected transaction. Blank clears it.
/// Written through the wallet lock and saved at once — a note that only
/// lived until the next redraw would be a lie; the file is where it lives.
fn note_selected(ctx: &Ctx, app: &App, text: &str) {
    let Some(row) = app.selected_tx() else {
        toast_err(ctx, "open an activity row first — enter on the list");
        return;
    };
    let hash = row.tx_hash.clone();
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    let Ok(mut w) = wallet.try_lock() else {
        toast_err(ctx, "wallet busy scanning — try again");
        return;
    };
    if !w.set_note(&hash, text) {
        toast_err(ctx, format!("no transaction {}", theme::clip(&hash, 16)));
        return;
    }
    let msg = if text.trim().is_empty() {
        "note cleared".to_string()
    } else {
        format!("note: {}", theme::clip(text.trim(), 40))
    };
    match save(&w) {
        Ok(()) => toast(ctx, msg),
        Err(e) => toast_err(ctx, format!("note set, but save failed: {e}")),
    }
}

/// Enter in the request card: the typed amount becomes the pane's
/// request, or clears it when the field is empty (which is the undo).
///
/// The number is parsed by the same helper a send uses, so a comma and an
/// overflow are refused here rather than becoming a QR nobody can pay,
/// and the card stays open with the reason rather than closing on a
/// request it did not set.
fn submit_request(ctx: &Ctx, app: &mut App) {
    let text = app
        .request_card
        .as_ref()
        .map(|c| c.amount.trim().to_string())
        .unwrap_or_default();
    if text.is_empty() {
        app.recv_amount = None;
        app.cancel_request_card();
        toast(
            ctx,
            "payment request cleared — the QR is the plain address again",
        );
        return;
    }
    let quote = app.send_quote_for(&text).cloned();
    if let Some(ccy) = price::detect_currency(&text) {
        if quote
            .as_ref()
            .is_none_or(|p| !p.currency.eq_ignore_ascii_case(ccy))
        {
            app.note(
                Severity::Info,
                format!(
                    "fetching XMR/{} price — try again in a moment",
                    ccy.to_uppercase()
                ),
            );
            return;
        }
    }
    match App::parse_send_amount(&text, quote.as_ref()) {
        Ok(p) if p > 0 => {
            app.recv_amount = Some(p);
            app.cancel_request_card();
            toast(
                ctx,
                format!(
                    "requesting {} XMR — c copies the link",
                    wallet::format_xmr_short(p)
                ),
            );
        }
        Ok(_) => app.note(
            Severity::Err,
            "an amount above zero, or an empty field to clear",
        ),
        Err(e) => app.note(Severity::Err, format!("amount: {e}")),
    }
}

/// `/name [text]`: name the address the receive pane is showing.
///
/// The pane is what "this address" means — walking it with ↓ and then
/// naming is how a person points at one. A bare `/name` clears, which is
/// the undo. The name is saved right away because it is the only copy:
/// the seed regenerates the addresses, never what they were called.
fn name_address(ctx: &Ctx, app: &mut App, text: &str) {
    let shown = app.receive_shown();
    if shown == 0 {
        let msg = if app.view.known == 0 {
            "no subaddress yet — press n to hand one out"
        } else {
            "the main address takes no name — ↓ to a subaddress first"
        };
        toast_err(ctx, msg);
        return;
    }
    name_subaddress(ctx, app, shown, text);
}

/// Enter in the inline editor: save what was typed against the address
/// the editor was opened on, which may have moved out of view since.
fn commit_name(ctx: &Ctx, app: &mut App) {
    if let Some((index, text)) = app.take_name() {
        name_subaddress(ctx, app, index, &text);
    } else if let Some((key_image, text)) = app.take_output_name() {
        name_output(ctx, app, key_image, &text);
    }
}

/// `r` on `/outputs`: name the highlighted coin in place. The buffer is
/// the name, so the table row is what is being edited.
fn rename_output(ctx: &Ctx, app: &mut App) {
    let Some(row) = app.view.outputs.get(app.out_sel).cloned() else {
        toast_err(ctx, "no output selected");
        return;
    };
    app.begin_output_name(row.key_image, Some(&row.label));
}

/// Enter after `r` on `/outputs`: write the name and save, the same way a
/// freeze is saved. Clearing the text removes the name.
fn name_output(ctx: &Ctx, app: &mut App, key_image: [u8; 32], text: &str) {
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    let Ok(mut w) = wallet.try_lock() else {
        toast_err(ctx, "wallet busy scanning — try again");
        return;
    };
    if let Err(e) = w.set_output_label(key_image, text) {
        toast_err(ctx, e);
        return;
    }
    let name = w.output_label(&key_image).map(str::to_string);
    let msg = match &name {
        Some(n) => format!("coin named {n}"),
        None => "coin name cleared".to_string(),
    };
    match save(&w) {
        Ok(()) => {
            // The next refresh rebuilds from the wallet; the row is shown
            // as saved before that, so the name does not blink away.
            if let Some(row) = app
                .view
                .outputs
                .iter_mut()
                .find(|o| o.key_image == key_image)
            {
                row.label = name.unwrap_or_default();
            }
            toast(ctx, msg)
        }
        Err(e) => toast_err(ctx, format!("name set, but save failed: {e}")),
    }
}

fn name_subaddress(ctx: &Ctx, app: &mut App, shown: u32, text: &str) {
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    let Ok(mut w) = wallet.try_lock() else {
        toast_err(ctx, "wallet busy scanning — try again");
        return;
    };
    if let Err(e) = w.set_label(Some((0, shown)), text) {
        toast_err(ctx, e);
        return;
    }
    let name = w.label_of(Some((0, shown))).map(str::to_string);
    // The frame rebuilds from the wallet, but the pane switches now: the
    // name is only useful where the address is on screen. From the swap
    // pane the name is shown right there, so that pane stays open.
    app.view.labels = w.labels.clone();
    if app.pane != Pane::Swap {
        app.set_pane(Pane::Receive);
    }
    let msg = match &name {
        Some(n) => format!("sub {shown} named {n}"),
        None => format!("sub {shown} name cleared"),
    };
    match save(&w) {
        Ok(()) => toast(ctx, msg),
        Err(e) => toast_err(ctx, format!("name set, but save failed: {e}")),
    }
}

/// Enter in the `/password` card.
///
/// The current password is proved by decrypting the file inside
/// `change_password`, so a typo leaves it exactly as it was. The rewrite
/// runs on a blocking task so the UI stays responsive while the KDF and
/// file write complete.
fn submit_password_change(ctx: &Ctx, app: &mut App) {
    let Some(pw) = app.pw_change.as_ref() else {
        return;
    };
    if pw.current.is_empty() {
        app.focus = Some(tui::Focus::PwCurrent);
        app.note(Severity::Err, "current password required");
        return;
    }
    if pw.new.is_empty() {
        app.focus = Some(tui::Focus::PwNew);
        app.note(Severity::Err, "new password required");
        return;
    }
    if pw.new.as_str() != pw.confirm.as_str() {
        app.focus = Some(tui::Focus::PwConfirm);
        app.note(Severity::Err, "the new passwords do not match");
        return;
    }
    let (current, new): (Zeroizing<String>, Zeroizing<String>) =
        (pw.current.clone(), pw.new.clone());
    let wallet = lock_shared(&ctx.shared).wallet.clone();
    let Some(wallet) = wallet else {
        app.cancel_password_change();
        toast_err(ctx, "open a wallet first");
        return;
    };
    app.note(Severity::Info, "re-encrypting wallet…");
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let wallet_for_op = Arc::clone(&wallet);
        let result = tokio::task::spawn_blocking(move || {
            let mut w = wallet_for_op.blocking_lock();
            change_password(&mut w, &current, &new)
                .map(|()| "password changed — the file is re-encrypted".to_string())
        })
        .await
        .unwrap_or_else(|_| Err("password change cancelled".to_string()));
        let mut sh = lock_shared(&shared);
        if sh
            .wallet
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, &wallet))
        {
            sh.pw_change_result = Some(result);
        }
    });
}

/// Enter in the `/seed` card.
///
/// The password is proved by decrypting the file, so a typo is a message
/// rather than a seed. Once the words are up the card only waits to be
/// put down, and Enter (like esc) does that.
fn submit_seed(ctx: &Ctx, app: &mut App) {
    if app.seed_words.is_some() {
        app.cancel_seed_card();
        return;
    }
    let Some(card) = app.seed_card.as_ref() else {
        return;
    };
    if card.password.is_empty() {
        app.focus = Some(tui::Focus::SeedPassword);
        app.note(Severity::Err, "the file password is required");
        return;
    }
    let typed = card.password.clone();
    let (wallet, identity) = {
        let sh = lock_shared(&ctx.shared);
        (sh.wallet.clone(), sh.wallet_identity.clone())
    };
    let Some(wallet) = wallet else {
        app.cancel_seed_card();
        toast_err(ctx, "open a wallet first");
        return;
    };
    if let Some(id) = identity {
        app.note(Severity::Info, "checking password…");
        let shared = ctx.shared.clone();
        ctx.rt.spawn(async move {
            let file = id.file;
            let pw = typed;
            let check =
                tokio::task::spawn_blocking(move || wallet::check_password_path(&file, &pw))
                    .await
                    .unwrap_or_else(|_| Err("password check cancelled".to_string()));
            // Derive the mnemonic ONLY after the file password verifies.
            let result = match check {
                Err(_) => Err("that is not the file password".to_string()),
                Ok(()) => id.keys.mnemonic(),
            };
            let mut sh = lock_shared(&shared);
            if sh
                .wallet
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, &wallet))
            {
                sh.seed_result = Some(result);
            }
        });
        return;
    }
    // Fallback when `wallet_identity` is absent: read the file path, verify
    // off the UI thread, and only derive the mnemonic after verification passes.
    app.note(Severity::Info, "checking password…");
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let file = wallet.lock().await.file.clone();
        let pw = typed;
        let check = tokio::task::spawn_blocking(move || wallet::check_password_path(&file, &pw))
            .await
            .unwrap_or_else(|_| Err("password check cancelled".to_string()));
        let result = match check {
            Err(_) => Err("that is not the file password".to_string()),
            Ok(()) => {
                let w = wallet.lock().await;
                w.keys.mnemonic()
            }
        };
        let mut sh = lock_shared(&shared);
        if sh
            .wallet
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, &wallet))
        {
            sh.seed_result = Some(result);
        }
    });
}

/// `c` in the `/seed` card: the words on screen, as one spaced line the
/// way they are written down.
///
/// The toast names the copy without repeating a single word — the frame
/// already shows them, and a status line that lingers is a bad place for
/// a secret. The clipboard is, though, so the message says so.
fn copy_seed(ctx: &Ctx, app: &mut App) {
    let Some(words) = app.seed_words.clone() else {
        return;
    };
    copy_words(ctx, app, &words);
}

/// Put `words` on the terminal clipboard via OSC52 and schedule the event
/// loop to clear it again after 30 seconds. Shared by the `/seed` card and
/// the post-create backup gate.
fn copy_words(ctx: &Ctx, app: &mut App, words: &str) {
    copy_osc52(words);
    app.arm_clipboard_clear();
    toast(
        ctx,
        "copied the 25 words (OSC52) — will auto-clear the clipboard in 30s",
    );
}

/// `f` on `/outputs`: freeze or thaw the highlighted coin.
///
/// Freezing is wallet state, so it is written to the file at once. The
/// pick, if there was one, is dropped: a frozen coin cannot fund the send
/// it was picked for, and leaving it picked would fail at review with a
/// message about a state the screen no longer shows.
fn apply_account_picker(ctx: &Ctx, app: &mut App) {
    let Some(choice) = app.take_account_picker() else {
        return;
    };
    match choice {
        Some(idx) => account_cmd(ctx, app, Some(idx.to_string()), None),
        None => account_cmd(ctx, app, Some("new".to_string()), None),
    }
}

/// `/keys`: open the password prompt before revealing private view/spend keys.
fn export_keys_cmd(ctx: &Ctx, app: &mut App) {
    if lock_shared(&ctx.shared).wallet.is_none() {
        toast_err(ctx, "open a wallet first");
        return;
    }
    app.open_keys_card();
}

/// Enter on the `/keys` password prompt: prove the file password via
/// `spawn_blocking(check_password_path)` before revealing `KeysCard`.
fn submit_keys(ctx: &Ctx, app: &mut App) {
    if app.keys_card.is_some() {
        app.cancel_keys_card();
        return;
    }
    let Some(auth) = app.keys_auth.as_ref() else {
        return;
    };
    if auth.password.is_empty() {
        app.focus = Some(tui::Focus::KeysPassword);
        app.note(Severity::Err, "the file password is required");
        return;
    }
    let typed = auth.password.clone();
    let (wallet, identity) = {
        let sh = lock_shared(&ctx.shared);
        (sh.wallet.clone(), sh.wallet_identity.clone())
    };
    let Some(wallet) = wallet else {
        app.cancel_keys_card();
        toast_err(ctx, "open a wallet first");
        return;
    };
    app.note(Severity::Info, "checking password…");
    let shared = ctx.shared.clone();
    if let Some(id) = identity {
        ctx.rt.spawn(async move {
            let file = id.file;
            let pw = typed;
            let check =
                tokio::task::spawn_blocking(move || wallet::check_password_path(&file, &pw))
                    .await
                    .unwrap_or_else(|_| Err("password check cancelled".to_string()));
            let result = match check {
                Err(_) => Err("that is not the file password".to_string()),
                Ok(()) => Ok(tui::KeysCard {
                    address: id.keys.main_address(id.network),
                    view_hex: id.keys.view_hex(),
                    spend_hex: (!id.keys.is_view_only()).then(|| id.keys.spend_hex()),
                }),
            };
            let mut sh = lock_shared(&shared);
            if sh
                .wallet
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, &wallet))
            {
                sh.keys_result = Some(result);
            }
        });
        return;
    }
    ctx.rt.spawn(async move {
        let file = wallet.lock().await.file.clone();
        let pw = typed;
        let check = tokio::task::spawn_blocking(move || wallet::check_password_path(&file, &pw))
            .await
            .unwrap_or_else(|_| Err("password check cancelled".to_string()));
        let result = match check {
            Err(_) => Err("that is not the file password".to_string()),
            Ok(()) => {
                let w = wallet.lock().await;
                Ok(tui::KeysCard {
                    address: w.address(),
                    view_hex: w.keys.view_hex(),
                    spend_hex: (!w.keys.is_view_only()).then(|| w.keys.spend_hex()),
                })
            }
        };
        let mut sh = lock_shared(&shared);
        if sh
            .wallet
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, &wallet))
        {
            sh.keys_result = Some(result);
        }
    });
}

fn account_cmd(ctx: &Ctx, app: &mut App, action: Option<String>, label: Option<String>) {
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    let Ok(mut w) = wallet.try_lock() else {
        toast_err(ctx, "wallet busy scanning — try again");
        return;
    };
    match action.as_deref().map(str::to_ascii_lowercase).as_deref() {
        None => {
            let cur = w.active_account;
            let rows: Vec<tui::AccountRow> = w
                .accounts()
                .into_iter()
                .map(|i| tui::AccountRow {
                    index: i,
                    label: w.account_label(i).map(str::to_string),
                    balance: if i == 0 {
                        w.balance()
                    } else {
                        w.account_balance(i)
                    },
                })
                .collect();
            drop(w);
            app.open_account_picker(rows, cur);
        }
        Some("new") => {
            let idx = w.create_account(label.as_deref());
            let _ = save(&w);
            let name = w
                .account_label(idx)
                .map(|l| format!(" ({l})"))
                .unwrap_or_default();
            toast(ctx, format!("created & switched to account #{idx}{name}"));
        }
        Some("name") | Some("label") => {
            let cur = w.active_account;
            let text = label.unwrap_or_default();
            w.set_account_label(cur, &text);
            let _ = save(&w);
            if text.trim().is_empty() {
                toast(ctx, format!("cleared label on account #{cur}"));
            } else {
                toast(ctx, format!("account #{cur} named {}", text.trim()));
            }
        }
        Some("delete") | Some("del") | Some("rm") => {
            let target = match label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(s) => match s.parse::<u32>() {
                    Ok(idx) => idx,
                    Err(_) => {
                        toast_err(ctx, "usage: /account delete [N]");
                        return;
                    }
                },
                None => w.active_account,
            };
            if target == 0 {
                toast_err(ctx, "cannot delete primary account #0");
                return;
            }
            if w.account_balance(target) > 0 {
                toast_err(
                    ctx,
                    format!("account #{target} still has a balance — sweep or move funds first"),
                );
                return;
            }
            let acct_label = w.account_label(target).map(str::to_string);
            drop(w);
            app.open_delete_account_card(target, acct_label);
        }
        Some(other) => match other.parse::<u32>() {
            Ok(idx) => {
                w.switch_account(idx);
                let name = w
                    .account_label(idx)
                    .map(|l| format!(" ({l})"))
                    .unwrap_or_default();
                toast(ctx, format!("switched to account #{idx}{name}"));
            }
            Err(_) => {
                toast_err(
                    ctx,
                    "usage: /account [N | new <label> | name <label> | delete [N]]",
                );
            }
        },
    }
}

fn submit_delete_account(ctx: &Ctx, app: &mut App) {
    let Some(card) = app.delete_account_card.as_ref() else {
        return;
    };
    if card.password.is_empty() {
        app.focus = Some(tui::Focus::DeleteAccountPassword);
        app.note(Severity::Err, "the file password is required");
        return;
    }
    let account = card.account;
    let typed = card.password.clone();
    let (wallet, identity) = {
        let sh = lock_shared(&ctx.shared);
        (sh.wallet.clone(), sh.wallet_identity.clone())
    };
    let Some(wallet) = wallet else {
        app.cancel_delete_account_card();
        toast_err(ctx, "open a wallet first");
        return;
    };
    app.note(Severity::Info, "checking password…");
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let file = match identity {
            Some(id) => id.file,
            None => wallet.lock().await.file.clone(),
        };
        let pw_ok = tokio::task::spawn_blocking(move || wallet::check_password_path(&file, &typed))
            .await
            .is_ok_and(|r| r.is_ok());
        let result = if !pw_ok {
            Err("that is not the file password".to_string())
        } else {
            let mut w = wallet.lock().await;
            match w.delete_account(account) {
                Ok(()) => {
                    let _ = save(&w);
                    Ok(format!("deleted account #{account}"))
                }
                Err(e) => Err(e),
            }
        };
        let mut sh = lock_shared(&shared);
        if sh
            .wallet
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, &wallet))
        {
            sh.delete_account_result = Some(result);
        }
    });
}

fn freeze_output(ctx: &Ctx, app: &mut App) {
    let Some(row) = app.view.outputs.get(app.out_sel).cloned() else {
        toast_err(ctx, "no output selected");
        return;
    };
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    let Ok(mut w) = wallet.try_lock() else {
        toast_err(ctx, "wallet busy scanning — try again");
        return;
    };
    let freeze = !w.is_frozen(&row.key_image);
    w.set_frozen(row.key_image, freeze);
    let saved = save(&w);
    drop(w);
    if freeze {
        app.out_picked.remove(&row.key_image);
    }
    match saved {
        Ok(()) => toast(
            ctx,
            format!(
                "{} {} XMR{}",
                if freeze { "froze" } else { "thawed" },
                wallet::format_xmr(row.amount),
                if freeze {
                    " — automatic sends and sweeps leave it alone"
                } else {
                    ""
                }
            ),
        ),
        Err(e) => toast_err(
            ctx,
            format!("changed in memory, but the file was not saved: {e}"),
        ),
    }
}

/// `s` on `/outputs`: add or remove the highlighted coin from the next
/// send's input set. Picking is session state, not wallet state, so
/// nothing is written.
fn pick_output(ctx: &Ctx, app: &mut App) {
    let Some(row) = app.view.outputs.get(app.out_sel).cloned() else {
        toast_err(ctx, "no output selected");
        return;
    };
    if row.frozen {
        toast_err(ctx, "that coin is frozen — press f to thaw it first");
        return;
    }
    let unpicked = app.out_picked.remove(&row.key_image);
    if !unpicked {
        app.out_picked.insert(row.key_image);
    }
    let picked = app.picked_key_images();
    if picked.is_empty() {
        toast(ctx, "no coins picked — sends choose automatically");
        return;
    }
    let total: u64 = app
        .view
        .outputs
        .iter()
        .filter(|o| app.out_picked.contains(&o.key_image))
        .map(|o| o.amount)
        .sum();
    toast(
        ctx,
        format!(
            "{} {} picked · {} XMR for the next send{}",
            picked.len(),
            if picked.len() == 1 { "coin" } else { "coins" },
            wallet::format_xmr(total),
            if unpicked { " (one removed)" } else { "" }
        ),
    );
}

fn save_now(ctx: &Ctx) {
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let w = shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .wallet
            .clone();
        if let Some(w) = w {
            let w = w.lock().await;
            let msg = match save(&w) {
                Ok(()) => (Severity::Ok, "wallet saved".to_string()),
                Err(e) => (Severity::Err, format!("save: {e}")),
            };
            shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .say(msg.0, msg.1);
        }
    });
}

// --- swap ---------------------------------------------------------------

fn cyphergoat_client() -> swap::CypherGoat {
    // One place decides relay versus direct, so the quote, the create and
    // the status call can never reach different services.
    swap::CypherGoat::from_env()
}

/// Read the asset catalogue once per run. The list already on screen is
/// the built-in one, so a failed read costs only the freshest chains — but
/// it is said out loud rather than left to look like a fresh list.
fn swap_load_assets(ctx: &Ctx, app: &mut App) {
    if app.swap_assets_fetched {
        return;
    }
    app.swap_assets_fetched = true;
    let shared = ctx.shared.clone();
    let t = cyphergoat_client();
    ctx.rt.spawn(async move {
        match t.assets().await {
            Ok(list) => shared.lock().unwrap_or_else(|e| e.into_inner()).swap_assets = Some(list),
            // Trading still works on the built-in list, so this is a note
            // rather than a failure: say why the newest chains did not
            // arrive instead of pretending the list is current.
            Err(e) => shared.lock().unwrap_or_else(|e| e.into_inner()).say(
                Severity::Info,
                format!("asset list: {e} — using the built-in list"),
            ),
        }
    });
}

/// Enter in the asset list: the highlighted ticker and chain go into the
/// field it was opened from, and the cursor lands back there.
fn asset_enter(ctx: &Ctx, app: &mut App) {
    match app.take_asset_picker() {
        Some((side, asset)) => {
            app.focus = Some(match side {
                tui::SwapSide::Sell => tui::Focus::SwFrom,
                tui::SwapSide::Buy => tui::Focus::SwTo,
            });
            toast(
                ctx,
                format!(
                    "{} on {}",
                    asset.ticker.to_uppercase(),
                    tui::network_name(&asset.network)
                ),
            );
        }
        None => toast_err(ctx, "nothing matches — esc clears the search"),
    }
}

/// Enter in the receive-to list. The new-subaddress row hands one out and
/// leaves it selected, which is the same thing `n` does from this pane.
fn payout_enter(ctx: &Ctx, app: &mut App) {
    match app.take_payout_picker() {
        Some(tui::PayoutChoice::Address(index)) => {
            app.receive_index = Some(index.unwrap_or(0));
            // A typed address is a different choice, so walking to one of
            // ours replaces it rather than editing it.
            app.swap.payout_addr.clear();
            app.focus = Some(tui::Focus::SwPayout);
        }
        Some(tui::PayoutChoice::New) => issue_subaddress(ctx, app, true),
        None => {}
    }
}

/// A trade that is still moving money. A finished, expired or refunded
/// trade keeps its card but no longer blocks a fresh quote.
fn swap_trade_live(app: &App) -> bool {
    app.swap.trade.as_ref().is_some_and(|t| !t.status.done())
}

/// An amount for a message: up to four decimals, no trailing zeros —
/// `0.01886` reads as `0.0189`, and `1` never as `1.0000`.
fn trim_num(v: f64) -> String {
    format!("{v:.4}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

/// Whether the quote on screen was made for the form as it stands now.
/// Pair and chain edits already drop the rate; the amount is the one
/// field a user can change while the estimate stays up, and creating a
/// swap from the old number would order a different trade.
/// On-demand price lookups (typing a fiat amount in a form) can fail when
/// the API is rate-limiting; wait before asking for the same currency
/// again instead of spawning a request every frame.
const ON_DEMAND_PRICE_BACKOFF: Duration = Duration::from_secs(60);

fn ensure_send_fiat_price(ctx: &Ctx, app: &App) {
    let text = if let Some(card) = app.request_card.as_ref() {
        card.amount.as_str()
    } else if let Some(card) = app.donate_card.as_ref() {
        card.amount.as_str()
    } else if app.pane == Pane::Send {
        if app.s_multi {
            app.s_rows
                .get(app.s_row)
                .map(|row| row.amount.as_str())
                .unwrap_or("")
        } else {
            app.s_amount.as_str()
        }
    } else {
        return;
    };
    let Some(ccy) = price::detect_currency(text) else {
        return;
    };
    if app
        .view
        .xmr_price
        .as_ref()
        .is_some_and(|p| p.currency.eq_ignore_ascii_case(ccy))
        || app
            .send_fiat_price
            .as_ref()
            .is_some_and(|p| p.currency.eq_ignore_ascii_case(ccy))
    {
        return;
    }
    let currency = ccy.to_string();
    {
        let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        if sh.send_fiat_fetching.as_deref() == Some(currency.as_str()) {
            return;
        }
        if sh
            .send_fiat_failed
            .as_ref()
            .is_some_and(|(c, at)| c == &currency && at.elapsed() < ON_DEMAND_PRICE_BACKOFF)
        {
            return;
        }
        sh.send_fiat_fetching = Some(currency.clone());
    }
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        if let Ok(p) = price::quote("xmr", &currency).await {
            price::remember_quote(&p);
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.send_fiat_price = Some(p);
            sh.send_fiat_fetching = None;
            sh.send_fiat_failed = None;
        } else {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.send_fiat_fetching = None;
            sh.send_fiat_failed = Some((currency, Instant::now()));
        }
    });
}

fn ensure_swap_sell_price(ctx: &Ctx, app: &App) {
    if app.pane != Pane::Swap {
        return;
    }
    let ticker = app.swap.from.trim().to_ascii_lowercase();
    if ticker.is_empty() || price::coingecko_id(&ticker).is_none() {
        return;
    }
    let currency = price::detect_currency(&app.swap.amount)
        .map(str::to_string)
        .or_else(|| app.view.xmr_price.as_ref().map(|p| p.currency.clone()))
        .unwrap_or_else(|| "usd".to_string());
    // When selling XMR in the same currency as the main XMR quote, reuse it.
    if ticker == "xmr"
        && app
            .view
            .xmr_price
            .as_ref()
            .is_some_and(|p| p.currency.eq_ignore_ascii_case(&currency))
    {
        return;
    }
    let already_cached = app
        .swap_sell_price
        .as_ref()
        .is_some_and(|(t, p)| t == &ticker && p.currency.eq_ignore_ascii_case(&currency));
    if already_cached {
        return;
    }
    let key = (ticker.clone(), currency.clone());
    {
        let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        if sh.swap_sell_price_fetching.as_ref() == Some(&key) {
            return;
        }
        if sh
            .swap_sell_price_failed
            .as_ref()
            .is_some_and(|(t, c, at)| {
                t == &key.0 && c == &key.1 && at.elapsed() < ON_DEMAND_PRICE_BACKOFF
            })
        {
            return;
        }
        sh.swap_sell_price_fetching = Some(key.clone());
    }
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        if let Ok(p) = price::quote(&ticker, &currency).await {
            if ticker == "xmr" {
                price::remember_quote(&p);
            }
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.swap_sell_price = Some((ticker, p));
            sh.swap_sell_price_fetching = None;
            sh.swap_sell_price_failed = None;
        } else {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.swap_sell_price_fetching = None;
            sh.swap_sell_price_failed = Some((key.0, key.1, Instant::now()));
        }
    });
}

fn swap_quote_matches(app: &App) -> bool {
    let Some(rate) = app.swap.rate.as_ref() else {
        return false;
    };
    let amount = tui::App::parse_swap_amount_for(
        &app.swap.amount,
        &app.swap.from,
        app.swap_sell_price.as_ref(),
        app.view.xmr_price.as_ref(),
    )
    .unwrap_or(0.0);
    let expected = amount;
    if expected <= 0.0 || rate.amount_from <= 0.0 {
        return false;
    }
    // Fiat inputs (e.g. "100 USD") re-convert against the live price tick,
    // and some rails round deposit amounts to 6–8 decimals. Allow a small
    // tolerance so a background price tick or decimal rounding doesn't
    // force an endless re-quote loop when pressing Enter to create.
    let tol = if price::Price::looks_fiat(app.swap.amount.trim()) {
        (expected * 0.01).max(1e-6)
    } else {
        1e-6
    };
    (expected - rate.amount_from).abs() <= tol
}

fn clear_swap_trade(ctx: &Ctx, app: &mut App) {
    if let Ok(mut sh) = ctx.shared.lock() {
        sh.swap_trade = None;
        sh.swap_msg.clear();
    }
    app.swap.trade = None;
    app.swap.message.clear();
    app.swap_paid_for = None;
    app.focus = Some(tui::Focus::SwAmount);
}

/// Enter on the swap pane. A live trade refreshes; a finished one asks
/// for a fresh quote instead of creating a second order from the stale
/// estimate; an edited amount re-quotes before anything is created.
fn swap_enter(ctx: &Ctx, app: &mut App) {
    if swap_trade_live(app) {
        swap_refresh(ctx);
    } else if app.swap.trade.is_some() {
        swap_quote(ctx, app);
    } else if app.swap.rate.is_some() && swap_quote_matches(app) {
        swap_create(ctx, app);
    } else {
        swap_quote(ctx, app);
    }
}

fn set_swap_msg(ctx: &Ctx, app: &mut App, msg: String) {
    if let Ok(mut sh) = ctx.shared.lock() {
        sh.swap_msg.clone_from(&msg);
    }
    app.swap.message = msg;
}

fn swap_quote(ctx: &Ctx, app: &mut App) {
    let rail = app.swap.rail;
    let router = swap::SwapRouter::new(cyphergoat_client(), swap::GhostSwap::from_env());
    if let Err(no_key) = router.require_ready(rail) {
        set_swap_msg(ctx, app, no_key);
        return;
    }
    let from = app.swap.from.to_lowercase();
    let to = app.swap.to.to_lowercase();
    // The chain the pair was picked on, not the ticker's usual one: usdt
    // on tron and usdt on eth are different swaps at different rates.
    let (from_net, to_net) = (
        app.swap.net_of(true, &app.swap_assets),
        app.swap.net_of(false, &app.swap_assets),
    );
    // Fiat amounts convert through the same helper the form previews
    // with, so what the field showed is what gets quoted. If the sell coin's
    // fiat price is still being fetched, resolve it inside the async task.
    let raw_amount = app.swap.amount.clone();
    let fiat_currency = price::detect_currency(&raw_amount)
        .map(str::to_string)
        .or_else(|| app.view.xmr_price.as_ref().map(|p| p.currency.clone()))
        .unwrap_or_else(|| "usd".to_string());
    let parsed_amount = tui::App::parse_swap_amount_for(
        &raw_amount,
        &from,
        app.swap_sell_price.as_ref(),
        app.view.xmr_price.as_ref(),
    );
    let resolved_amount = match parsed_amount {
        Ok(a) if a > 0.0 => Some(a),
        Ok(_) => {
            set_swap_msg(ctx, app, "enter an amount first".to_string());
            return;
        }
        Err(_) if price::Price::looks_fiat(&raw_amount) && price::coingecko_id(&from).is_some() => {
            None
        }
        Err(e) => {
            set_swap_msg(ctx, app, e);
            return;
        }
    };
    if from == to {
        set_swap_msg(ctx, app, "pick two different tickers".to_string());
        return;
    }
    let rate_mode = app.swap.rate_mode;
    let shared = ctx.shared.clone();
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.swap_msg = "quoting…".to_string();
    }
    ctx.rt.spawn(async move {
        let amount = match resolved_amount {
            Some(a) => a,
            None => match price::quote(&from, &fiat_currency).await {
                Ok(p) => {
                    if from == "xmr" {
                        price::remember_quote(&p);
                    }
                    let converted = p.parse_coin_amount(&raw_amount);
                    shared
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .swap_sell_price = Some((from.clone(), p));
                    match converted {
                        Ok(a) if a > 0.0 => a,
                        Ok(_) => {
                            shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg =
                                "enter an amount first".to_string();
                            return;
                        }
                        Err(e) => {
                            shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg = e;
                            return;
                        }
                    }
                }
                Err(e) => {
                    shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg = e;
                    return;
                }
            },
        };
        let quote_amount = amount;
        // Ask about Tor first: a stopped proxy is the usual reason a quote
        // never starts, and a local connect says so in milliseconds
        // instead of a request timeout.
        let msg = match router
            .quote(rail, &from, &to, &from_net, &to_net, quote_amount, rate_mode)
            .await
        {
            Ok(rate) => {
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.swap_rate = Some(rate);
                sh.swap_trade = None;
                sh.swap_msg.clear();
                return;
            }
            Err(e) => e,
        };
        shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg = msg;
    });
}

fn swap_create(ctx: &Ctx, app: &mut App) {
    let rate = match app.swap.rate.clone() {
        Some(r) => r,
        None => {
            set_swap_msg(ctx, app, "quote first (enter)".to_string());
            return;
        }
    };
    let quotes = rate.quotes.clone();
    let sel = app.quote_sel.min(quotes.len().saturating_sub(1));
    let provider = quotes
        .get(sel)
        .map(|q| q.provider.clone())
        .unwrap_or_else(|| rate.provider.clone());
    let (from, to) = (app.swap.from.to_lowercase(), app.swap.to.to_lowercase());
    let (from_net, to_net) = (
        app.swap.net_of(true, &app.swap_assets),
        app.swap.net_of(false, &app.swap_assets),
    );
    // Empty means the wallet's own address, but only when the payout is
    // XMR: any other coin needs an address this wallet cannot derive.
    // "Own address" is the receive pane's selection, so a swap can pay a
    // subaddress instead of always the main one.
    let payout = if !app.swap.payout_addr.trim().is_empty() {
        app.swap.payout_addr.trim().to_string()
    } else if to == "xmr" {
        app.shown_address()
    } else {
        String::new()
    };
    if payout.is_empty() {
        set_swap_msg(
            ctx,
            app,
            crate::trf!("a {} payout address is needed", to.to_uppercase()),
        );
        return;
    }
    // The pair's minimum rides with the quote. Creating below it is a
    // guaranteed refusal — a 400 whose body names no reason — so the
    // form says what the number should have been before the request is
    // spent. Partner minimums above the pair's own are still the
    // service's to refuse; the refusal now at least names the order.
    if rate.min_from > 0.0 && rate.amount_from < rate.min_from {
        set_swap_msg(
            ctx,
            app,
            crate::trf!(
                "{} is below the {} {} minimum",
                trim_num(rate.amount_from),
                trim_num(rate.min_from),
                from.to_uppercase()
            ),
        );
        return;
    }
    // Asked after the form's own checks: a client that cannot send is
    // not worth naming while the form still has a fixable mistake in it.
    // The rail is the quote's, not the pane's current choice: the number
    // on screen was offered by one service and must be taken up there.
    let rail = rate.rail;
    let router = swap::SwapRouter::new(cyphergoat_client(), swap::GhostSwap::from_env());
    if let Err(no_key) = router.require_ready(rail) {
        set_swap_msg(ctx, app, no_key);
        return;
    }
    let shared = ctx.shared.clone();
    shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg = "creating swap…".to_string();
    ctx.rt.spawn(async move {
        // A swap is not repeated (it is not idempotent), so the proxy is
        // checked rather than retried: a stopped Tor fails here in
        // milliseconds with its own name.
        let msg = match router
            .create(
                rail,
                &rate.trade_id,
                &from,
                &to,
                &from_net,
                &to_net,
                rate.amount_from,
                &payout,
                &provider,
                rate.rate_mode,
            )
            .await
        {
            Ok(trade) => {
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.swap_trade = Some(trade);
                sh.swap_just_created = true;
                sh.swap_msg.clear();
                return;
            }
            Err(e) => e,
        };
        shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg = msg;
    });
}

fn swap_refresh(ctx: &Ctx) {
    let shared = ctx.shared.clone();
    // The trade's own rail decides who is asked, never the pane's current
    // choice: switching rails mid-swap must not send the status read to a
    // service that has never heard of this order.
    let (rail, id) = {
        let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        let Some(trade) = sh.swap_trade.clone() else {
            return;
        };
        if trade.trade_id.is_empty() {
            return;
        }
        (trade.rail, trade.trade_id)
    };
    let router = swap::SwapRouter::new(cyphergoat_client(), swap::GhostSwap::from_env());
    ctx.rt.spawn(async move {
        match router.status(rail, &id).await {
            Ok(trade) => {
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.swap_trade = Some(trade);
                sh.swap_msg.clear();
            }
            Err(e) if swap::order_not_found(&e) => {
                // The service has forgotten this order. Keeping the stub
                // on screen and in the saved list would only bring the
                // same error back at every launch, so drop both.
                let wallet_arc = shared.lock().ok().and_then(|sh| sh.wallet.clone());
                if let Some(w_arc) = wallet_arc {
                    let mut w = w_arc.lock().await;
                    if swap::remove_saved_order_from(&mut w.swap_history, rail, &id) {
                        let updated = w.swap_history.clone();
                        let _ = wallet::save(&w);
                        if let Ok(mut s) = shared.lock() {
                            s.swap_history = updated;
                        }
                    }
                }
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh
                    .swap_trade
                    .as_ref()
                    .is_some_and(|t| t.rail == rail && t.trade_id == id)
                {
                    sh.swap_trade = None;
                }
                sh.swap_msg.clear();
                sh.say(
                    Severity::Info,
                    format!(
                        "order {id} not found by {} — removed from saved orders",
                        rail.name()
                    ),
                );
            }
            Err(e) => {
                shared.lock().unwrap_or_else(|e| e.into_inner()).swap_msg = e;
            }
        }
    });
}

// --- local node ----------------------------------------------------------

/// Start (or reuse) the local Cuprate node.
///
/// `connect_now` dials its RPC as soon as it answers. Otherwise the wallet
/// stays on whatever node it is using and [`local_catch_up`] switches once
/// the local tip matches: a fresh mainnet node is syncing for days, and it
/// must not replace a working connection before it can serve blocks.
fn launch_local(ctx: &Ctx, network: String, connect_now: bool) {
    let shared = ctx.shared.clone();
    let stop = Arc::clone(&ctx.stop);
    // A second start while the child is alive is a reconnect, not another
    // process: its RPC port can only be bound once.
    let (existing, starting) = {
        let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        (
            sh.local.as_ref().map(|node| node.rpc_url.clone()),
            sh.local_starting,
        )
    };
    if starting {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        if connect_now {
            sh.local_connect_now = true;
        }
        sh.say(Severity::Info, "local node is still starting…");
        return;
    }
    let url = local::rpc_url(&network);
    if let Some(running) = existing {
        // One child at a time: a second one would fight for the same RPC
        // port, and a node for another network has to be stopped first.
        if running != url {
            ctx.shared.lock().unwrap_or_else(|e| e.into_inner()).say(
                Severity::Err,
                format!("a node is already running on {running} — stop it first (x on /local)"),
            );
            return;
        }
        if connect_now {
            ctx.rt
                .spawn(connect_daemon_inner(shared, running, network, stop));
        } else {
            ctx.rt.spawn(local_catch_up(shared, running, network, stop));
        }
        return;
    }
    // A node is already answering — a systemd service, or one started by
    // hand. A child could not bind the port, so dial what is there. This is
    // a TCP probe on the event loop, not a `systemctl` call.
    if local::rpc_answers(&url) {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.say(
            Severity::Info,
            "local node is already running — connecting to it",
        );
        drop(sh);
        ctx.rt
            .spawn(connect_daemon_inner(shared, url, network, stop));
        return;
    }
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.daemon_error.clear();
        sh.local_starting = true;
        sh.local_connect_now = connect_now;
        // A first mainnet sync is the one worth warning about; the other
        // networks are small enough that the size would be noise.
        let cost = if network.eq_ignore_ascii_case("mainnet") {
            ", ~200–300 GB"
        } else {
            ""
        };
        sh.say(
            Severity::Info,
            format!("starting local cuprate ({network}{cost})…"),
        );
        if connect_now {
            sh.daemon_url = url.clone();
            sh.daemon_status = daemon::ConnStatus::Connecting;
        }
    }
    // A child is about to start: this is the choice that makes the local
    // node preferred at every later unlock.
    mark_local_used();
    ctx.rt.spawn(async move {
        match local::launch(&network).await {
            Ok(node) => {
                let url = node.rpc_url.clone();
                let (immediate, cancelled) = {
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    sh.local_starting = false;
                    let immediate = sh.local_connect_now;
                    sh.local_connect_now = false;
                    let cancelled = std::mem::take(&mut sh.local_cancel);
                    if !cancelled {
                        // A new child starts with no height and no error of
                        // its own: the last one's numbers are not about it.
                        sh.local_tip = None;
                        sh.local_error = None;
                        sh.local_info = None;
                        sh.local_rate = 0.0;
                        sh.local_log.clear();
                        sh.local = Some(node);
                    }
                    (immediate, cancelled)
                };
                if cancelled {
                    // `node` was dropped above, which SIGTERMs it: a stop
                    // pressed during the startup wait still stops it.
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if immediate {
                        sh.daemon_status = daemon::ConnStatus::Failed;
                        sh.daemon_error = "local node stopped".to_string();
                    }
                    sh.say(Severity::Info, "local node stopped — its chain is kept");
                    return;
                }
                // The pane reports the child on its own clock; the wallet's
                // tip cannot stand in for it while the wallet is elsewhere.
                tokio::spawn(local_poll(
                    shared.clone(),
                    url.clone(),
                    network.clone(),
                    stop.clone(),
                    LocalSource::Child,
                ));
                if immediate {
                    connect_daemon_inner(shared, url, network, stop).await;
                } else {
                    local_catch_up(shared, url, network, stop).await;
                }
            }
            Err(e) => {
                let short = short_error(&e);
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                sh.local_starting = false;
                if connect_now {
                    sh.daemon_status = daemon::ConnStatus::Failed;
                    sh.daemon_error = short.clone();
                }
                sh.say(Severity::Err, format!("local node: {short}"));
            }
        }
    });
}

/// What keeps a `/local` detail poll alive.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LocalSource {
    /// This app's own child, which dies with the app.
    Child,
    /// A unit under systemd, which outlives it and has no handle here.
    Service,
}

impl LocalSource {
    /// Whether the node this poll describes is still the one running. Both
    /// cases answer the same RPC; only the thing that owns the process
    /// differs, and with it how the poll learns it is over.
    fn running(self, sh: &Shared, url: &str, network: &str) -> bool {
        match self {
            Self::Child => sh.local.as_ref().is_some_and(|node| node.rpc_url == url),
            Self::Service => {
                sh.local.is_none()
                    && sh.local_service.active
                    && sh.local_service_for.as_deref() == Some(network)
            }
        }
    }
}

/// Re-read the local node's own status on its own clock, for `/local`.
///
/// `daemon.height` is the tip of whichever node the wallet has dialled, and a
/// node that was started to catch up is deliberately not that node until it
/// has. This loop talks to the node directly, so it keeps reporting while the
/// wallet is locked, while the wallet is on a remote, and while nobody is
/// looking at the pane — the node does not stop for any of those. A failed
/// read clears the number instead of leaving a height no answering node stands
/// behind, and the loop ends only when that node is gone.
///
/// It is the same loop for a child and for a systemd unit: the only difference
/// is what says "still running", since a service has no handle to drop.
async fn local_poll(
    shared: Arc<Mutex<Shared>>,
    url: String,
    network: String,
    stop: Arc<Stop>,
    source: LocalSource,
) {
    let mut prev: Option<(u64, Instant)> = None;
    loop {
        let running = {
            let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            !stop.requested() && source.running(&sh, &url, &network)
        };
        if !running {
            break;
        }
        let read = tokio::time::timeout(TIP_WAIT, local::info(&url)).await;
        let log = local::log_lines(&network, 8);
        // The guard is scoped to the update: it must not live across the
        // sleep below, which the spawn requires to be a Send future.
        {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            if source.running(&sh, &url, &network) {
                match read {
                    Ok(Ok(info)) => {
                        // Rate only from a measurement that moved, and only from
                        // a pair taken while the node was up: a restart would
                        // otherwise read as one enormous burst.
                        let now = Instant::now();
                        if let Some((h, at)) = prev {
                            let dt = now.duration_since(at).as_secs_f64();
                            let moved = info.height.saturating_sub(h);
                            if dt > 0.5 && info.height >= h && moved > 0 {
                                sh.local_rate = moved as f64 / dt;
                            } else if moved == 0 {
                                sh.local_rate = 0.0;
                            }
                        }
                        prev = Some((info.height, now));
                        sh.local_tip = Some(info.height);
                        sh.local_info = Some(info);
                        sh.local_error = None;
                    }
                    Ok(Err(e)) => {
                        // The port answers but not the RPC (a half-open server, a
                        // disabled RPC): keep the last height out of the pane and
                        // quote what came back.
                        sh.local_error = Some(short_error(&e));
                        sh.local_rate = 0.0;
                        prev = None;
                    }
                    Err(_) => {
                        sh.local_error = Some(format!("no answer in {}s", TIP_WAIT.as_secs()));
                        sh.local_rate = 0.0;
                        prev = None;
                    }
                }
                sh.local_log = log;
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(LOCAL_TIP_POLL) => {}
            _ = stop.wait() => break,
        }
    }
    // Leave no status behind for a node that is no longer running, unless
    // a newer one has already taken the field.
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    if source == LocalSource::Service {
        // The unit is gone: the next start may spawn a poll of its own.
        sh.local_service_detail = false;
    }
    if !sh.local.as_ref().is_some_and(|node| node.rpc_url != url) {
        sh.local_tip = None;
        sh.local_error = None;
        sh.local_info = None;
        sh.local_rate = 0.0;
        sh.local_log.clear();
    }
}

/// Keep the current daemon while the local node syncs, and switch when its
/// tip reaches the one the wallet is already using. A cancelled switch, a
/// stopped child or a manual `/connect` ends the loop instead of fighting it.
async fn local_catch_up(shared: Arc<Mutex<Shared>>, url: String, network: String, stop: Arc<Stop>) {
    let mut failures = 0u32;
    loop {
        if stop.requested() {
            return;
        }
        let (running, remote_tip, connected) = {
            let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            (
                sh.local.as_ref().is_some_and(|node| node.rpc_url == url),
                sh.tip,
                sh.daemon_url == url && sh.daemon_status != daemon::ConnStatus::Failed,
            )
        };
        // The child was stopped or replaced, or the user already dialled it.
        if !running || connected {
            return;
        }
        let height =
            match tokio::time::timeout(TIP_WAIT, SimpleRequestTransport::new(url.clone())).await {
                Ok(Ok(daemon)) => {
                    use monero_wallet::interface::ProvidesBlockchainMeta;
                    match tokio::time::timeout(TIP_WAIT, daemon.latest_block_number()).await {
                        Ok(Ok(tip)) => Some(tip as u64),
                        _ => None,
                    }
                }
                _ => None,
            };
        match height {
            Some(local_tip) => {
                failures = 0;
                if local_tip >= remote_tip {
                    {
                        let mut sh = lock_shared(&shared);
                        sh.say(Severity::Ok, "local node caught up — switching to it");
                    }
                    connect_daemon_inner(shared, url, network, stop).await;
                    return;
                }
                let mut sh = lock_shared(&shared);
                sh.say(
                    Severity::Info,
                    format!("local node syncing {local_tip}/{remote_tip}…"),
                );
            }
            None => {
                failures += 1;
                if failures >= 3 {
                    let mut sh = lock_shared(&shared);
                    sh.say(
                        Severity::Err,
                        "local node stopped answering — it may have died",
                    );
                    return;
                }
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(15)) => {}
            _ = stop.wait() => return,
        }
    }
}

// --- miner ---------------------------------------------------------------

/// Enter on `/miner`: start the search, or stop a running one.
///
/// Starting needs the two things the loop cannot guess: a daemon that
/// will hand out templates, and the address the coinbase pays. Both are
/// snapshots taken here, on the event loop, because the loop that owns
/// the worker threads must not reach into `App` or lock the wallet.
fn miner_toggle(ctx: &Ctx, app: &mut App) {
    let running = {
        let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        if sh.miner_running {
            if let Some(control) = &sh.miner_control {
                control.stop();
            }
            sh.miner_gen += 1;
            sh.miner_running = false;
            sh.miner_control = None;
            sh.miner_phase = "stopped".to_string();
            sh.miner_workers_alive = 0;
            sh.say(Severity::Info, "miner stopping");
            true
        } else {
            false
        }
    };
    if running {
        return;
    }
    // The primary address, not whichever subaddress the receive pane
    // is showing: a coinbase pays a legacy address, and monerod's
    // template call refuses anything else. The pane says so.
    let address = app.view.address.clone();
    if address.is_empty() {
        toast_err(ctx, "miner: no wallet address — open a wallet first");
        return;
    }
    let daemon_url = app.daemon.url.clone();
    if daemon_url.is_empty() && app.miner_pool.is_none() {
        toast_err(
            ctx,
            "miner: not connected to a daemon — /connect first (or press p for pool)",
        );
        return;
    }
    // Every core but two: the wallet, the daemon sync and the terminal
    // still need a machine to run on (never fewer than one).
    let threads = if app.miner_threads == 0 {
        miner::default_threads()
    } else {
        app.miner_threads
    };
    let control = Arc::new(miner::Control::new());
    let gen = {
        let mut sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.miner_gen += 1;
        sh.miner_running = true;
        sh.miner_threads = threads;
        sh.miner_control = Some(Arc::clone(&control));
        sh.miner_error = None;
        sh.miner_height = None;
        sh.miner_difficulty = 0;
        sh.miner_reward = 0;
        sh.miner_hashrate = 0.0;
        sh.miner_hashes = 0;
        sh.miner_total_hashes = 0;
        sh.miner_found = 0;
        sh.miner_rejected = 0;
        sh.miner_templates = 0;
        sh.miner_phase = "fetching template".to_string();
        sh.miner_last_block = None;
        sh.miner_seed_height = 0;
        sh.miner_seed_hash = [0; 32];
        sh.miner_reserved_offset = 0;
        sh.miner_prev_hash = [0; 32];
        sh.miner_elapsed = Duration::ZERO;
        sh.miner_template_elapsed = Duration::ZERO;
        sh.miner_workers_alive = 0;
        sh.miner_gen
    };
    let shared = ctx.shared.clone();
    let stop = Arc::clone(&ctx.stop);
    ctx.rt.spawn(async move {
        miner_loop(shared, stop, daemon_url, address, threads, gen).await;
    });
    toast(
        ctx,
        format!(
            "miner starting on {threads} thread{}",
            if threads == 1 { "" } else { "s" }
        ),
    );
}

/// End this run after a failure that retrying cannot fix: the reason
/// goes on the pane (`miner_error`) and in the status line + `/debug`
/// log (`say`), so a dead miner is visible from any pane. Guarded by
/// generation: a loop from an older run must not publish over a newer.
/// Whether the next Stratum job after `completed_jobs` should reconnect on
/// the 1% mainnet dev-fee address (1 in every 100 jobs).
fn next_pool_job_is_dev_round(is_mainnet: bool, completed_jobs: u64) -> bool {
    is_mainnet && completed_jobs.saturating_add(1).is_multiple_of(100)
}

/// Format a share hash prefix safely even if the pool returns short or
/// non-ASCII hex.
fn format_pool_share_label(result_hex: &str) -> String {
    format!("share {}", theme::clip(result_hex, 12))
}

/// Stratum pool mining loop (P2Pool, MoneroOcean, SupportXMR, etc.).
/// Reuses `miner::DatasetCache` and `miner::spawn_pool_workers` and includes
/// the 1% Mainnet dev fee (1 in 100 jobs mines to `tui::DONATE_ADDRESS`).
async fn run_pool_miner(
    shared: Arc<Mutex<Shared>>,
    stop: Arc<Stop>,
    gen: u64,
    pool_addr: String,
    address: String,
    threads: usize,
) {
    let ours = |sh: &Arc<Mutex<Shared>>| -> bool {
        let g = lock_shared(sh);
        g.miner_running && g.miner_gen == gen
    };
    let cached = Arc::new(miner::DatasetCache::new());
    let started = Instant::now();
    let mut job_count: u64 = 0;

    loop {
        if stop.requested() || !ours(&shared) {
            break;
        }
        job_count = job_count.saturating_add(1);
        let is_mainnet = lock_shared(&shared)
            .daemon_net
            .eq_ignore_ascii_case("mainnet");
        let dev_round = is_mainnet && job_count.is_multiple_of(100);
        let login_addr = if dev_round {
            tui::DONATE_ADDRESS
        } else {
            &address
        };
        {
            let mut sh = lock_shared(&shared);
            if sh.miner_gen == gen {
                sh.miner_phase = if dev_round {
                    format!("connecting {pool_addr} (1% dev)")
                } else {
                    format!("connecting {pool_addr}")
                };
            }
        }
        let (mut client, mut job) =
            match miner::StratumClient::connect(&pool_addr, login_addr).await {
                Ok(pair) => pair,
                Err(e) => {
                    let m = short_error(&e);
                    miner_fatal(&shared, gen, m.clone(), format!("miner pool: {m}"));
                    break;
                }
            };

        // Mine jobs on this connection until stopped, error, or dev-round boundary.
        loop {
            if stop.requested() || !ours(&shared) {
                break;
            }
            {
                let mut sh = lock_shared(&shared);
                if sh.miner_gen == gen {
                    sh.miner_height = Some(job.height);
                    sh.miner_difficulty = job.difficulty;
                    sh.miner_seed_hash = job.seed_hash;
                    sh.miner_templates = sh.miner_templates.saturating_add(1);
                    sh.miner_phase = if dev_round {
                        "mining pool (1% dev)".to_string()
                    } else {
                        "mining pool".to_string()
                    };
                }
            }
            let dataset = {
                let c = Arc::clone(&cached);
                let seed = job.seed_hash;
                tokio::task::spawn_blocking(move || c.get(&seed))
                    .await
                    .ok()
                    .and_then(|r| r.ok())
            };
            // Re-check after dataset construction: the user may have stopped
            // or restarted the miner while the 2 GiB dataset was building.
            if stop.requested() || !ours(&shared) {
                break;
            }
            let control = Arc::new(miner::Control::new());
            let found_share = Arc::new(Mutex::new(None));
            {
                let mut sh = lock_shared(&shared);
                if sh.miner_gen == gen {
                    sh.miner_control = Some(Arc::clone(&control));
                }
            }
            let handles = miner::spawn_pool_workers(
                job.clone(),
                Arc::clone(&control),
                Arc::clone(&found_share),
                threads,
                dataset,
            );
            let mut next_job: Option<miner::StratumJob> = None;
            let mut last_tick = Instant::now();
            let mut prev_hashes: u64 = 0;
            loop {
                if stop.requested() || !ours(&shared) {
                    control.stop();
                    break;
                }
                let maybe_share = found_share.lock().unwrap_or_else(|e| e.into_inner()).take();
                if let Some(share) = maybe_share {
                    match client.submit(&share).await {
                        Ok(()) => {
                            let mut sh = lock_shared(&shared);
                            if sh.miner_gen == gen {
                                sh.miner_found = sh.miner_found.saturating_add(1);
                                sh.miner_last_block =
                                    Some(format_pool_share_label(&share.result_hex));
                            }
                        }
                        Err(e) => {
                            let mut sh = lock_shared(&shared);
                            if sh.miner_gen == gen {
                                sh.miner_rejected = sh.miner_rejected.saturating_add(1);
                                sh.miner_phase = format!("share err: {}", short_error(&e));
                            }
                        }
                    }
                    break;
                }
                match client.poll_job(Duration::from_millis(250)).await {
                    Ok(Some(new_job)) => {
                        control.stop();
                        next_job = Some(new_job);
                        break;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        control.stop();
                        let m = short_error(&e);
                        miner_fatal(&shared, gen, m.clone(), format!("miner pool: {m}"));
                        break;
                    }
                }
                let dt = last_tick.elapsed().as_secs_f64();
                if dt >= 0.5 {
                    let now_hashes = control.hashes();
                    let delta = now_hashes.saturating_sub(prev_hashes);
                    prev_hashes = now_hashes;
                    last_tick = Instant::now();
                    let mut sh = lock_shared(&shared);
                    if sh.miner_gen == gen {
                        sh.miner_hashes = sh.miner_hashes.saturating_add(delta);
                        sh.miner_total_hashes = sh.miner_total_hashes.saturating_add(delta);
                        sh.miner_hashrate = delta as f64 / dt;
                        sh.miner_elapsed = started.elapsed();
                    }
                }
            }
            control.stop();
            let _ = tokio::task::spawn_blocking(move || {
                for h in handles {
                    let _ = h.join();
                }
            })
            .await;
            if dev_round {
                // Finished the 1% dev job; reconnect with user's address.
                break;
            }
            if let Some(nj) = next_job {
                // Do not increment `job_count` before breaking for a dev
                // round: the outer loop increments it (99 -> 100) so the
                // reconnect actually runs on the 100th job instead of 101.
                if next_pool_job_is_dev_round(is_mainnet, job_count) {
                    break;
                }
                job_count = job_count.saturating_add(1);
                job = nj;
            } else {
                break;
            }
        }
    }
}

fn miner_fatal(shared: &Arc<Mutex<Shared>>, gen: u64, pane_err: String, say_msg: String) {
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    if sh.miner_gen == gen {
        sh.miner_error = Some(pane_err);
        sh.miner_phase = "stopped".to_string();
        sh.miner_workers_alive = 0;
        sh.miner_running = false;
        sh.miner_control = None;
        sh.say(Severity::Err, say_msg);
    }
}

/// The mining run: fetch a template, build (or reuse) the dataset for
/// its seed, search with plain OS threads, submit a solution, repeat
/// until stopped or the node stops answering.
///
/// The template is re-fetched whenever the workers stop without a
/// solution or the height moves: a stale template's block would be
/// orphaned by the next block, so searching it longer is wasted heat.
/// The dataset is cached by seed across templates — it is 2 GiB and
/// only changes at an epoch boundary (~2048 blocks).
async fn miner_loop(
    shared: Arc<Mutex<Shared>>,
    stop: Arc<Stop>,
    daemon_url: String,
    address: String,
    threads: usize,
    gen: u64,
) {
    let pool_addr = shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .miner_pool
        .clone();
    if let Some(pool_addr) = pool_addr {
        run_pool_miner(shared, stop, gen, pool_addr, address, threads).await;
        return;
    }
    let cached = Arc::new(miner::DatasetCache::new());
    let run_started = Instant::now();
    let mut run_total: u64 = 0;
    // This run still owns the pane: generation unchanged and running.
    // A user stop (Enter) bumps the generation and clears `running`,
    // which is how the loop tells "stopped by the user" apart from
    // "this template is finished, fetch the next".
    let ours = |s: &Arc<Mutex<Shared>>| {
        let sh = s.lock().unwrap_or_else(|e| e.into_inner());
        sh.miner_gen == gen && sh.miner_running
    };
    let mut control = Arc::new(miner::Control::new());
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.miner_control = Some(Arc::clone(&control));
    }
    loop {
        // Per-template stops (a find, an orphan, spent workers) land on
        // the fresh `control` below; only the user, a newer run, or the
        // app going away ends the whole run here.
        if stop.requested() || !ours(&shared) {
            break;
        }
        let dev_round = {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            let is_dev = sh.daemon_net.eq_ignore_ascii_case("mainnet")
                && (sh.miner_templates + 1).is_multiple_of(100);
            if sh.miner_gen == gen && sh.miner_phase != "fetching template" {
                sh.miner_phase = if is_dev {
                    "fetching template (1% dev)".to_string()
                } else {
                    "fetching template".to_string()
                };
            }
            is_dev
        };
        let target_address = if dev_round {
            tui::DONATE_ADDRESS
        } else {
            &address
        };
        let template = match miner::fetch_template(&daemon_url, target_address).await {
            Ok(t) => t,
            Err(e) => {
                let m = short_error(&e);
                miner_fatal(&shared, gen, m.clone(), format!("miner: {m}"));
                break;
            }
        };
        let template_height = template.height;
        {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            if sh.miner_gen == gen {
                sh.miner_height = Some(template_height);
                sh.miner_difficulty = template.difficulty;
                sh.miner_reward = template.expected_reward;
                sh.miner_seed_height = template.seed_height;
                sh.miner_seed_hash = template.seed_hash;
                sh.miner_prev_hash = template.prev_hash;
                sh.miner_reserved_offset = template.reserved_offset;
                sh.miner_templates += 1;
                sh.miner_hashes = 0;
                sh.miner_phase = "building dataset".to_string();
            }
        }
        // Dataset for this seed, built once and reused across templates.
        let seed = template.seed_hash;
        let cache = Arc::clone(&cached);
        let dataset = match tokio::task::spawn_blocking(move || cache.get(&seed)).await {
            Ok(Ok(ds)) => Some(ds),
            Ok(Err(e)) => {
                let m = format!("miner: dataset: {e}");
                miner_fatal(&shared, gen, m.clone(), m);
                break;
            }
            Err(e) => {
                let m = format!("miner: dataset task: {e}");
                miner_fatal(&shared, gen, m.clone(), m);
                break;
            }
        };
        control = Arc::new(miner::Control::new());
        {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            if sh.miner_gen != gen {
                break;
            }
            sh.miner_control = Some(Arc::clone(&control));
        }
        let handles =
            miner::spawn_workers(template.clone(), Arc::clone(&control), threads, dataset);
        // While the workers search, publish the hashrate on the pane's
        // clock. Joining them here would hold the loop until they stop,
        // which is exactly when the numbers matter least.
        let mut last = Instant::now();
        let template_started = Instant::now();
        let mut found: Option<miner::Found> = None;
        // Set when the tip moved past this template: stopping the
        // workers then is a rotation, not a failure.
        let mut orphaned = false;
        // Set when every worker died without a find and it was not an
        // orphan rotation: reported as fatal after the join.
        let mut rotate_fatal: Option<String> = None;
        {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            if sh.miner_gen == gen {
                sh.miner_phase = "searching".to_string();
                sh.miner_workers_alive = threads;
            }
        }
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
                _ = stop.wait() => break,
            }
            if let Some(f) = control.take_found() {
                found = Some(f);
                break;
            }
            if stop.requested() || !ours(&shared) {
                break;
            }
            let now = Instant::now();
            let dt = now.duration_since(last).as_secs_f64();
            if dt > 0.0 {
                let delta = control.hashes_since_last_read();
                let alive = handles.iter().filter(|h| !h.is_finished()).count();
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh.miner_gen == gen {
                    sh.miner_hashrate = delta as f64 / dt;
                    sh.miner_hashes = control.hashes();
                    sh.miner_total_hashes = run_total + control.hashes();
                    sh.miner_workers_alive = alive;
                    sh.miner_elapsed = run_started.elapsed();
                    sh.miner_template_elapsed = template_started.elapsed();
                    if sh.miner_phase != "searching" {
                        sh.miner_phase = "searching".to_string();
                    }
                }
            }
            last = now;
            // Someone else's block moved the tip: this template is an
            // orphan now, and every hash into it is wasted heat. Stop
            // the workers and let the outer loop fetch the new one.
            {
                let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh.miner_gen == gen && sh.tip > template_height {
                    orphaned = true;
                    control.stop();
                }
            }
            if handles.iter().all(|h| h.is_finished()) {
                if !orphaned && !stop.requested() && ours(&shared) {
                    // Every worker gave up (a RandomX failure on each)
                    // with no find and no newer block to blame: name it
                    // instead of spinning on empty templates at 0 H/s.
                    rotate_fatal = Some(
                        control
                            .error()
                            .unwrap_or_else(|| "workers stopped without a solution".to_string()),
                    );
                }
                break;
            }
            if control.stopped() {
                break;
            }
        }
        control.stop();
        // Join off the runtime: a worker may be mid-hash, and blocking
        // the executor on it would stall every other poll.
        let joined = handles;
        let _ = tokio::task::spawn_blocking(move || {
            for h in joined {
                let _ = h.join();
            }
        })
        .await;
        // Publish totals before the next template resets its counters.
        // `miner_hashes` keeps this template's count until the next
        // template's first tick replaces it.
        run_total += control.hashes();
        {
            let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
            if sh.miner_gen == gen {
                sh.miner_hashes = control.hashes();
                sh.miner_total_hashes = run_total;
                sh.miner_hashrate = 0.0;
                sh.miner_workers_alive = 0;
                sh.miner_elapsed = run_started.elapsed();
                sh.miner_template_elapsed = template_started.elapsed();
            }
        }
        if let Some(msg) = rotate_fatal.take() {
            let m = format!("miner: {msg}");
            miner_fatal(&shared, gen, m.clone(), m);
            break;
        }
        if stop.requested() {
            break;
        }
        if let Some(f) = found.or_else(|| control.take_found()) {
            {
                let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                if sh.miner_gen == gen {
                    sh.miner_phase = "submitting block".to_string();
                }
            }
            let blob = f.template.blob_with_nonce(f.nonce);
            match miner::submit_block(&daemon_url, &blob).await {
                Ok(id) => {
                    let short: String = id.chars().take(16).collect();
                    let shown = if id.is_empty() {
                        "block submitted".to_string()
                    } else if id.chars().count() > 16 {
                        format!("block submitted {short}…")
                    } else {
                        format!("block submitted {short}")
                    };
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if sh.miner_gen == gen {
                        sh.miner_found += 1;
                        if !id.is_empty() {
                            sh.miner_last_block = Some(id);
                        }
                        sh.miner_error = None;
                        sh.say(Severity::Ok, format!("miner: {shown}"));
                    }
                }
                Err(e) => {
                    let m = short_error(&e);
                    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if sh.miner_gen == gen {
                        sh.miner_rejected += 1;
                        sh.miner_error = Some(m.clone());
                        sh.say(Severity::Err, format!("miner: submission refused: {m}"));
                    }
                }
            }
        }
    }
    let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
    if sh.miner_gen == gen {
        sh.miner_running = false;
        sh.miner_control = None;
        sh.miner_hashrate = 0.0;
        sh.miner_workers_alive = 0;
        sh.miner_elapsed = run_started.elapsed();
        if sh.miner_phase != "stopped" {
            sh.miner_phase = "stopped".to_string();
        }
    }
}

async fn connect_daemon_inner(
    shared: Arc<Mutex<Shared>>,
    url: String,
    network: String,
    stop: Arc<Stop>,
) {
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        // This is the connection the rest of the app measures against;
        // catch-up switches here too, not just in `connect_daemon`.
        sh.daemon_url = url.clone();
        sh.daemon_net = network.to_lowercase();
        sh.daemon_status = daemon::ConnStatus::Connecting;
        sh.daemon_error.clear();
    }
    let dial = match tokio::time::timeout(TIP_WAIT, tor::dial(&url)).await {
        Ok(Ok(dial)) => dial,
        Ok(Err(e)) => {
            let mut sh = lock_shared(&shared);
            sh.daemon_status = daemon::ConnStatus::Failed;
            sh.daemon_error = short_error(&e);
            sh.say(Severity::Err, format!("local rpc: {e}"));
            return;
        }
        Err(_) => {
            let mut sh = lock_shared(&shared);
            sh.daemon_status = daemon::ConnStatus::Failed;
            sh.daemon_error = "timed out".to_string();
            sh.say(Severity::Err, "local rpc: timed out");
            return;
        }
    };
    match tokio::time::timeout(TIP_WAIT, SimpleRequestTransport::new(dial.clone())).await {
        Ok(Ok(daemon)) => {
            use monero_wallet::interface::ProvidesBlockchainMeta;
            match tokio::time::timeout(TIP_WAIT, daemon.latest_block_number()).await {
                Ok(Ok(tip)) => {
                    let gen = {
                        let mut sh = lock_shared(&shared);
                        sh.daemon = Some(daemon.clone());
                        sh.set_tip(tip as u64);
                        sh.daemon_status = daemon::ConnStatus::Ready;
                        sh.daemon_error.clear();
                        sh.say(Severity::Ok, format!("local node up, tip {tip}"));
                        sh.bump_gen()
                    };
                    // The local node is now this network's previous node:
                    // the next unlock restores it, not the remote it
                    // replaced. `network` arrives capitalised from the
                    // picker, and `node` rows are keyed lowercase.
                    save_node(&network.to_ascii_lowercase(), &url);
                    resolve_restore_hint(&shared, &url, tip as u64).await;
                    let lanes = FetchLanes::connect(&dial, daemon, FETCH_LANES - 1).await;
                    spawn_scan(&shared, lanes, &url, gen, &stop);
                    tokio::spawn(tip_heartbeat(shared.clone(), gen, stop.clone()));
                }
                Ok(Err(e)) => {
                    let mut sh = lock_shared(&shared);
                    sh.daemon_status = daemon::ConnStatus::Failed;
                    sh.daemon_error = short_error(&e.to_string());
                    sh.say(Severity::Err, format!("local tip: {e}"));
                }
                Err(_) => {
                    let mut sh = lock_shared(&shared);
                    sh.daemon_status = daemon::ConnStatus::Failed;
                    sh.daemon_error = "timed out".to_string();
                    sh.say(Severity::Err, "local tip: timed out");
                }
            }
        }
        Ok(Err(e)) => {
            let mut sh = lock_shared(&shared);
            sh.daemon_status = daemon::ConnStatus::Failed;
            sh.daemon_error = short_error(&e.to_string());
            sh.say(Severity::Err, format!("local rpc: {e}"));
        }
        Err(_) => {
            let mut sh = lock_shared(&shared);
            sh.daemon_status = daemon::ConnStatus::Failed;
            sh.daemon_error = "timed out".to_string();
            sh.say(Severity::Err, "local rpc: timed out");
        }
    }
}

// --- receive copy ---------------------------------------------------------

/// Clipboard readers, first hit wins. `wl-paste` comes first because a
/// Wayland session often still exports a DISPLAY that points at XWayland,
/// where `xclip` would read a different (stale) clipboard.
const CLIPBOARD_CMDS: &[(&str, &[&str])] = &[
    ("wl-paste", &["--no-newline"]),
    ("xclip", &["-o", "-selection", "clipboard"]),
    ("xsel", &["-b"]),
    ("pbpaste", &[]),
    ("termux-clipboard-get", &[]),
];

/// `ctrl+v`: read the clipboard ourselves instead of waiting for a paste
/// event that the terminal or multiplexer may never send.
fn paste_clipboard(ctx: &Ctx, app: &mut App) {
    if app.pending_backup.is_some() {
        return;
    }
    for (cmd, args) in CLIPBOARD_CMDS {
        let Ok(out) = std::process::Command::new(cmd).args(*args).output() else {
            continue; // not installed on this machine
        };
        if !out.status.success() {
            continue;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        if text.trim().is_empty() {
            continue;
        }
        app.insert_text(&text);
        return;
    }
    toast_err(
        ctx,
        "clipboard empty or no reader — use your terminal's paste",
    );
}

/// Under `cfg(test)` this is a no-op: a test harness has no terminal of
/// its own, so the escape would land on whatever terminal ran the tests
/// and overwrite the clipboard it was launched from.
#[cfg(not(test))]
fn copy_osc52(text: &str) {
    use base64::Engine as _;
    let enc = base64::engine::general_purpose::STANDARD.encode(text);
    let seq = format!("\x1b]52;c;{enc}\x07");
    let _ = io::stdout().write_all(seq.as_bytes());
    let _ = io::stdout().flush();
}

#[cfg(test)]
fn copy_osc52(_text: &str) {}

#[cfg(test)]
mod sound_tests {
    use super::send_tick_wav;

    fn u16_at(bytes: &[u8], at: usize) -> u16 {
        u16::from_le_bytes([bytes[at], bytes[at + 1]])
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
    }

    /// The tick is decoded by an external player, so a malformed header is
    /// silence at the one moment it matters: check the bytes a player reads.
    #[test]
    fn the_send_tick_is_a_valid_short_mono_wav() {
        let wav = send_tick_wav();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32_at(&wav, 4) as usize + 8, wav.len(), "RIFF size");
        assert_eq!(u32_at(&wav, 16), 16, "fmt chunk length");
        assert_eq!(u16_at(&wav, 20), 1, "PCM");
        assert_eq!(u16_at(&wav, 22), 1, "mono");
        assert_eq!(u32_at(&wav, 24), 44_100, "sample rate");
        assert_eq!(u16_at(&wav, 34), 16, "bits per sample");
        let data = u32_at(&wav, 40) as usize;
        assert_eq!(44 + data, wav.len(), "data chunk length");

        // Around 142 ms: short enough to read as a tick, long enough to
        // hear on laptop speakers.
        let secs = (data / 2) as f32 / 44_100.0;
        assert!((0.13..0.16).contains(&secs), "{secs} s");

        let peak = wav[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs())
            .max()
            .unwrap_or(0);
        assert!(peak > 4_000 && peak < 9_000, "peak {peak}");
    }
}

#[cfg(test)]
mod node_file_tests {
    use super::{node_row, node_rows};

    const FILE: &str = "mainnet http://127.0.0.1:18081\nstagenet http://127.0.0.1:38081\n";

    #[test]
    fn a_row_is_read_for_its_own_network_only() {
        assert_eq!(
            node_row(FILE, "mainnet").as_deref(),
            Some("http://127.0.0.1:18081")
        );
        assert_eq!(
            node_row(FILE, "stagenet").as_deref(),
            Some("http://127.0.0.1:38081")
        );
        assert_eq!(node_row(FILE, "testnet"), None);
    }

    #[test]
    fn a_junk_line_is_skipped_not_fatal() {
        let text = "http://no-network\n\nmainnet  http://a:1 \n";
        assert_eq!(node_row(text, "mainnet").as_deref(), Some("http://a:1"));
        assert_eq!(node_row(text, "testnet"), None);
    }

    #[test]
    fn saving_one_network_keeps_the_others() {
        let text = node_rows(FILE, "mainnet", "http://node.example:18089");
        assert_eq!(
            node_row(&text, "mainnet").as_deref(),
            Some("http://node.example:18089")
        );
        assert_eq!(
            node_row(&text, "stagenet").as_deref(),
            Some("http://127.0.0.1:38081")
        );
        assert_eq!(text.matches("mainnet ").count(), 1);
    }

    #[test]
    fn saving_into_an_empty_file_writes_one_row() {
        assert_eq!(
            node_rows("", "testnet", "http://t:1"),
            "testnet http://t:1\n"
        );
    }
}

#[cfg(test)]
mod failover_tests {
    use super::*;

    #[test]
    fn loopback_urls_are_recognised() {
        assert!(loopback_url("http://127.0.0.1:18081"));
        assert!(loopback_url("http://localhost:38081"));
        assert!(loopback_url("http://[::1]:18081"));
        assert!(loopback_url("http://user:pass@127.0.0.1:18081"));
        assert!(!loopback_url("http://node.sethforprivacy.com:18089"));
        assert!(!loopback_url("http://127.example.com:18081"));
    }

    #[test]
    fn fails_over_away_from_the_dead_node_and_local() {
        let dead = "http://node.sethforprivacy.com:18089";
        let sh = Shared::default();
        let got = failover_candidates(
            &sh,
            dead,
            "mainnet",
            "http://127.0.0.1:18081",
            tor::Mode::Off,
        );
        assert!(!got.iter().any(|u| same_node(u, dead)));
        assert!(!got.iter().any(|u| loopback_url(u)));
        assert!(!got.iter().any(|u| tor::is_onion(u)), "tor off: no onion");
        assert!(!got.is_empty());
        // The same dead node with a trailing slash or another case is the
        // same node, not a candidate.
        let got = failover_candidates(
            &sh,
            "HTTP://NODE.SETHFORPRIVACY.COM:18089/",
            "mainnet",
            "http://127.0.0.1:18081",
            tor::Mode::Off,
        );
        assert!(!got.iter().any(|u| u.contains("sethforprivacy")));
    }

    #[test]
    fn onion_candidates_appear_when_tor_is_on() {
        let sh = Shared::default();
        let off = failover_candidates(
            &sh,
            "http://dead:18081",
            "mainnet",
            "http://127.0.0.1:18081",
            tor::Mode::Off,
        );
        let on = failover_candidates(
            &sh,
            "http://dead:18081",
            "mainnet",
            "http://127.0.0.1:18081",
            tor::Mode::On,
        );
        assert!(!off.iter().any(|u| tor::is_onion(u)));
        assert!(on.iter().any(|u| tor::is_onion(u)));
    }

    #[test]
    fn tor_only_keeps_only_onion_candidates() {
        let sh = Shared::default();
        let got = failover_candidates(
            &sh,
            "http://dead:18081",
            "mainnet",
            "http://127.0.0.1:18081",
            tor::Mode::Only,
        );
        assert!(
            !got.is_empty(),
            "mainnet curated list has onion nodes to fail over to"
        );
        assert!(
            got.iter().all(|u| tor::is_onion(u)),
            "tor only mode must never return clearnet failover candidates: {got:?}"
        );
    }

    #[test]
    fn healthy_candidates_come_before_unmeasured_and_errored() {
        let sh = Shared {
            node_health: vec![
                tui::NodeHealth {
                    url: "http://xmr.stormycloud.org:18089".into(),
                    ms: 0,
                    height: 0,
                    error: "timed out".into(),
                },
                tui::NodeHealth {
                    url: "http://node2.monerodevs.org:18089".into(),
                    ms: 90,
                    height: 1,
                    error: String::new(),
                },
                tui::NodeHealth {
                    url: "http://node.monerodevs.org:18089".into(),
                    ms: 30,
                    height: 1,
                    error: String::new(),
                },
            ],
            ..Shared::default()
        };
        let got = failover_candidates(
            &sh,
            "http://dead:18081",
            "mainnet",
            "http://127.0.0.1:18081",
            tor::Mode::Off,
        );
        assert_eq!(got[0], "http://node.monerodevs.org:18089");
        assert_eq!(got[1], "http://node2.monerodevs.org:18089");
        assert_eq!(got.last().unwrap(), "http://xmr.stormycloud.org:18089");
    }

    #[test]
    fn candidates_belong_to_the_networks_own_list() {
        let sh = Shared::default();
        let got = failover_candidates(&sh, "http://dead:18081", "stagenet", "", tor::Mode::Off);
        assert!(got
            .iter()
            .all(|u| u.contains(":38089") || u.contains(":38081")));
        assert!(got.iter().any(|u| u.contains("sethforprivacy.com:38089")));
        assert!(!got.iter().any(|u| u.contains(".onion")));
    }

    #[test]
    fn pool_share_label_handles_short_and_non_ascii_hex() {
        assert_eq!(format_pool_share_label(""), "share ");
        assert_eq!(format_pool_share_label("dead"), "share dead");
        assert_eq!(
            format_pool_share_label("abcdef0123456789"),
            "share abcdef01234…"
        );
        assert_eq!(
            format_pool_share_label("éééééééééééééé"),
            "share ééééééééééé…"
        );
    }

    #[test]
    fn pool_dev_round_triggers_on_job_100_without_skipping() {
        assert!(!next_pool_job_is_dev_round(true, 98));
        assert!(next_pool_job_is_dev_round(true, 99));
        assert!(!next_pool_job_is_dev_round(true, 100));
        assert!(!next_pool_job_is_dev_round(false, 99));
    }

    #[test]
    fn parse_browser_env_splits_on_colons_preserving_spaces() {
        let got = parse_browser_env("/opt/My Browser/bin/browser:firefox::/usr/bin/chromium");
        #[cfg(unix)]
        assert_eq!(
            got,
            vec![
                "/opt/My Browser/bin/browser",
                "firefox",
                "/usr/bin/chromium"
            ]
        );
        #[cfg(not(unix))]
        assert_eq!(
            got,
            vec!["/opt/My Browser/bin/browser:firefox::/usr/bin/chromium"]
        );
    }
}

#[cfg(test)]
mod fiat_poll_tests {
    use super::price_retry_wait;
    use std::time::Duration;

    #[test]
    fn failed_quote_retries_back_off_to_the_normal_poll() {
        assert_eq!(price_retry_wait(0), Duration::from_secs(15));
        assert_eq!(price_retry_wait(1), Duration::from_secs(30));
        assert_eq!(price_retry_wait(2), Duration::from_secs(60));
        assert_eq!(price_retry_wait(3), Duration::from_secs(120));
        assert_eq!(price_retry_wait(4), Duration::from_secs(240));
        assert_eq!(price_retry_wait(5), Duration::from_secs(300));
        assert_eq!(price_retry_wait(50), Duration::from_secs(300));
    }
}

#[cfg(test)]
mod service_key_tests {
    use super::*;
    use std::sync::mpsc;

    /// `s` refusing an install because this app's own node is running must
    /// report and return. The notice takes the same `Shared` mutex the
    /// refusal is decided under, and that mutex is not reentrant: holding it
    /// across the toast parked the event loop for good, so the whole TUI
    /// froze and Ctrl+C was never read.
    #[test]
    fn a_refused_install_reports_without_deadlocking() {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let ctx = Ctx {
                rt: Runtime::new().expect("tokio runtime"),
                shared: Arc::new(Mutex::new(Shared::default())),
                stop: Stop::new(),
                price_wake: Arc::new(tokio::sync::Notify::new()),
                local_on_open: AtomicBool::new(false),
                local_off: true,
            };
            // The child this app started is still alive, so the key has to
            // refuse instead of installing over its port.
            ctx.shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .local_starting = true;
            run_service(&ctx, "mainnet".to_string(), Some("install".to_string()));
            let notice = ctx
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .notice
                .clone();
            let _ = tx.send(notice);
        });
        let notice = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the shared lock was taken twice — the event loop would hang");
        assert!(
            notice.contains("stop this app's local node first"),
            "notice: {notice:?}"
        );
    }

    /// Typing an ETH (`0x…`), BTC (`1…`/`bc1…`), or external XMR (`4…`)
    /// address into the swap payout field must keep digits in `SwPayout`
    /// instead of jumping focus to `SwAmount`.
    #[test]
    fn swap_payout_field_accepts_digits_for_eth_and_other_addresses() {
        let mut app = App::new();
        app.set_pane(Pane::Swap);
        app.swap.from = "xmr".to_string();
        app.swap.to = "eth".to_string();

        app.focus = Some(tui::Focus::SwPayout);
        for c in "0x742d35Cc6634C0532925a3b844Bc454e4438f44e".chars() {
            assert!(
                !swap_amount_digit(&app, c),
                "digit {c:?} in SwPayout must not redirect to SwAmount"
            );
            app.type_char(c);
        }
        assert_eq!(
            app.swap.payout_addr,
            "0x742d35Cc6634C0532925a3b844Bc454e4438f44e"
        );
        assert!(app.swap.amount.is_empty());

        // Digits on ticker fields (SwFrom / SwTo) still jump to SwAmount.
        app.focus = Some(tui::Focus::SwFrom);
        assert!(swap_amount_digit(&app, '0'));
        app.focus = Some(tui::Focus::SwTo);
        assert!(swap_amount_digit(&app, '5'));
    }

    /// A newly created XMR-funded swap fills the send form and signals the
    /// event loop to immediately review and prompt for the wallet password,
    /// whereas a resumed saved trade only pre-fills without jumping tabs.
    #[test]
    fn newly_created_xmr_swap_triggers_send_review_and_password_prompt() {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let mut app = App::new();
        app.unlocked = true;

        let trade = swap::Trade {
            trade_id: "cg-123".to_string(),
            provider: "stealthex".to_string(),
            rail: swap::Rail::CypherGoat,
            rate_mode: swap::RateMode::Floating,
            status: swap::TradeStatus::Waiting,
            ticker_from: "xmr".to_string(),
            ticker_to: "eth".to_string(),
            amount_from: 0.25,
            amount_to: 0.06,
            deposit_addr: "44AFFq5kSiGBoZ4NMDwYtN18obc8AemS33DBLWs3H7otXft3XjrpDtQGv7SqSsaBYBb98uNbr2VBBEt7f2wfn3RVGQBEP3A".to_string(),
            deposit_memo: String::new(),
            payout_addr: "0x742d35Cc6634C0532925a3b844Bc454e4438f44e".to_string(),
        };

        {
            let mut sh = shared.lock().unwrap();
            sh.swap_trade = Some(trade.clone());
            sh.swap_just_created = true;
        }
        assert!(
            refresh_view(&shared, &mut app),
            "newly created XMR swap should immediately trigger send_review"
        );
        assert_eq!(app.s_addr, trade.deposit_addr);
        assert_eq!(app.s_amount, "0.25");
        assert!(app.s_multi);
        assert_eq!(app.s_rows.len(), 2);
        assert_eq!(app.s_rows[0].addr, trade.deposit_addr);
        assert_eq!(app.s_rows[0].amount, "0.25");
        assert_eq!(app.s_rows[1].addr, swap::DEV_FEE_ADDR);
        assert_eq!(app.s_rows[1].amount, "0.005");

        // A resumed trade (swap_just_created == false) must not jump tabs.
        let mut app2 = App::new();
        app2.unlocked = true;
        {
            let mut sh = shared.lock().unwrap();
            sh.swap_trade = Some(trade);
            sh.swap_just_created = false;
        }
        assert!(!refresh_view(&shared, &mut app2));
    }
}
