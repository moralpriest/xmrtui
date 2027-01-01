mod bootstrap_cli;
mod cmd;
mod daemon;
mod i18n;
#[cfg(test)]
mod render_tests;
mod theme;
mod tui;

#[path = "main/command_runner.rs"]
mod command_runner;
#[path = "main/connection.rs"]
mod connection;
#[path = "main/contacts_cards.rs"]
mod contacts_cards;
#[path = "main/daemon_tasks.rs"]
mod daemon_tasks;
#[path = "main/files.rs"]
mod files;
#[path = "main/input.rs"]
mod input;
#[path = "main/interactions.rs"]
mod interactions;
#[path = "main/local_ops.rs"]
mod local_ops;
#[path = "main/miner_ops.rs"]
mod miner_ops;
#[path = "main/node_commands.rs"]
mod node_commands;
#[path = "main/overlay.rs"]
mod overlay;
#[path = "main/pointer.rs"]
mod pointer;
#[path = "main/scan.rs"]
mod scan;
#[path = "main/send.rs"]
mod send;
#[path = "main/settings.rs"]
mod settings;
#[path = "main/support.rs"]
mod support;
#[path = "main/swap_ops.rs"]
mod swap_ops;
#[path = "main/wallet_actions.rs"]
mod wallet_actions;
#[path = "main/wallet_flow.rs"]
mod wallet_flow;
use command_runner::*;
use connection::*;
use contacts_cards::*;
use daemon_tasks::*;
use files::*;
use input::*;
use interactions::*;
use local_ops::*;
use miner_ops::*;
use node_commands::*;
use overlay::*;
use pointer::*;
use scan::*;
use send::*;
use settings::*;
use support::*;
use swap_ops::*;
use wallet_actions::*;
use wallet_flow::*;
#[cfg(test)]
mod tests;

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
