//! Real wallet logic on top of `monero-wallet`.
//!
//! Keys, encrypted store, background scanning, sends. CLSAG only, so
//! pre-RingCT outputs can't be spent. Payments to the wallet's
//! subaddresses — account 0's and those of the other accounts a CLI
//! wallet may have created — are scanned and count toward the balance.
//! Sends pick inputs from the whole wallet and return change to the main
//! address by default; a [`SendSource::Address`] restricts both the
//! spend and its change to that one address. The scanned range grows past
//! the highest subaddress the chain has used, and
//! [`OpenWallet::rescan_from`] re-reads from a height on demand.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Write as _,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    aead::{Aead, Payload},
    ChaCha20Poly1305, KeyInit, Nonce,
};
use curve25519_dalek::{EdwardsPoint, Scalar as DalekScalar};
use monero_seed::{Language, Seed};
use rand_core::{OsRng, RngCore};
use tokio::task::JoinSet;
use zeroize::{Zeroize, Zeroizing};

use monero_address::Network;
use monero_daemon_rpc::MoneroDaemon;
use monero_oxide::{
    io::VarInt,
    primitives::keccak256,
    ringct::{EncryptedAmount, RctBase, RctType},
    transaction::{Input, Transaction, TransactionPrefix},
};
use monero_simple_request_rpc::SimpleRequestTransport;
use monero_wallet::{
    address::{MoneroAddress, SubaddressIndex},
    ed25519::{Commitment, Point, Scalar},
    interface::{
        FeePriority, FeeRate, ProvidesBlockchain, ProvidesBlockchainMeta, ProvidesTransactions,
        ProvidesUnvalidatedBlockchain, ProvidesUnvalidatedFeeRates, ProvidesUnvalidatedOutputs,
        ProvidesUnvalidatedScannableBlocks, ProvidesUnvalidatedTransactions, PublishTransaction,
        ScannableBlock,
    },
    send::{Change, SignableTransaction, TransactionKeys},
    OutputWithDecoys, Scanner, ViewPair, WalletOutput,
};

pub type Daemon = MoneroDaemon<SimpleRequestTransport>;

/// Monero's 10-block spend lock for new outputs.
pub const UNLOCK_WINDOW: u64 = 10;
pub const RING_LEN: u8 = 16;

/// Longest note a transaction can carry. Prose, not a memo field: two
/// lines of a terminal is all the detail screen ever shows.
pub const NOTE_MAX: usize = 200;

/// Subaddresses scanned per account: minor indices 1..=200 on account 0
/// and 0..=200 on the other accounts.
///
/// wallet2's default minor lookahead is 200, which is also how far
/// monero-wallet-cli looks past the last subaddress it has seen. Services
/// that hand out an address per deposit can use indices far above zero,
/// so scanning only the main address silently hides their payments.
pub const SUBADDRESS_LOOKAHEAD: u32 = 200;
/// Accounts scanned: major indices 0..50.
///
/// wallet2's default account lookahead, and the range monero-wallet-cli
/// restores with. This app only ever creates account 0, but a wallet
/// shared with the CLI can hold funds in any account there, so they are
/// scanned for rather than assumed empty. Registration is deferred to
/// the first scan (`prepare_scan`), because it derives a key pair per
/// subaddress and a wallet opened and closed without scanning should not
/// pay for it.
pub const SUBADDRESS_ACCOUNTS: u32 = 50;
/// Longest subaddress name accepted, in characters.
///
/// A name is painted on the same row as `sub 12`, the amount and the
/// date, so a paragraph would push the transaction hash off the screen.
/// Forty fits the widest table this app draws with the index in front.
pub const LABEL_MAX: usize = 40;
/// Connections used to fetch blocks while syncing. One transport makes
/// exactly one request at a time. A current daemon answers a whole chunk
/// in that request (`get_blocks.bin`); an old one still costs a round
/// trip per block, which is when extra lanes buy throughput. Measured
/// on a cooperative public node, before the bulk fetch: 8 lanes
/// 18 blocks/s, 16 lanes 22, 24 lanes 27, 48 lanes 45 over 100-block
/// batches, and ~100 blocks/s at 48 lanes when the batch is large enough
/// (2,000) to keep every lane busy. A different node gave 17 at 48 lanes
/// over 5,000 blocks, so the path and the node matter as much as the lane
/// count. 16 is the default to stay a reasonable guest: past that the
/// gain is a node's patience, not our code.
pub const FETCH_LANES: usize = 16;

/// Blocks per `get_blocks.bin` request, and the unit one lane takes.
///
/// One response is the whole chunk. A public node that still sends an
/// all-zero `prunable_hash` falls back to per-block JSON inside that
/// same call; 250 stays under a typical response cap either way.
pub const FETCH_CHUNK: u64 = 250;
const MAGIC: &[u8; 8] = b"XMRWAL02";
/// Header layout: 8B magic + 4B m_cost (KiB) + 4B t_cost + 4B p_cost + 16B salt + 12B nonce.
const HEADER_LEN: usize = 8 + 4 + 4 + 4 + 16 + 12;
/// Production Argon2id KDF parameters: 64 MiB RAM, 3 passes, 1 lane.
pub const ARGON2_M_COST_KIB: u32 = 65_536;
pub const ARGON2_T_COST: u32 = 3;
pub const ARGON2_P_COST: u32 = 1;
/// Hard ceiling on header-declared Argon2 memory (1 GiB) to prevent OOM DoS
/// from a maliciously crafted wallet file.
const MAX_ARGON2_M_COST_KIB: u32 = 1_048_576;
const MAX_ARGON2_T_COST: u32 = 64;
const MAX_ARGON2_P_COST: u32 = 16;

mod key_images;
mod keys;
pub use key_images::{
    apply_key_images, decode_key_images, export_key_images, fetch_key_images_status,
    KeyImageImport, KeyImageRecord,
};
pub use keys::seed_language_from_code;
use keys::{fold_balances, register_subaddresses, widened_range};
pub use keys::{key_image, Keys};

// --- restore height -----------------------------------------------------
//
// A seed has no birthday. Derivation yields two keys and nothing about
// when the wallet was funded, so without a height the only sound start is
// genesis — days of scanning. Three cheaper sources, most exact first:
//
// 1. the earliest receive this machine has already seen for that address,
// 2. the txid of the first deposit (the daemon knows its block),
// 3. the date of the first deposit (block timestamps, binary searched).

/// Blocks scanned near the tip before the older history is backfilled.
///
/// A region's result is only complete once all of it is scanned (spends
/// need the outputs they spend), so this is the time-to-first-answer:
/// 5,000 blocks is about a week of chain, a quarter of an hour at
/// typical sync rates, against days for a mainnet restore from block 0.
///
/// The two regions are disjoint, so the near-tip pass leaves a gap: a
/// spend of an output from inside that gap cannot be matched yet, which
/// is why the balance stays provisional until the backfill joins up.
pub const FAST_WINDOW: u64 = 5_000;

/// Blocks of back-off before a timestamp-derived height: 720 is a day at
/// Monero's two-minute target, enough to absorb clock skew and a date-only
/// answer. Starting early costs a day of scan; starting late hides funds.
pub const RESTORE_MARGIN: u64 = 720;

/// The plaintext `fingerprint -> earliest receive height` index, beside
/// the wallet directory. It stores a truncated hash of the (public)
/// address, never a key, so restoring a seed this machine has scanned
/// before starts at its first receive instead of at block 0.
pub fn restore_index_path() -> PathBuf {
    default_dir()
        .parent()
        .map(|p| p.join("restore-index"))
        .unwrap_or_else(|| PathBuf::from("restore-index"))
}

/// FNV-1a over the main address. Only used to recognise a wallet: a
/// collision can only make a restore start earlier (the index keeps the
/// minimum), never later.
fn fingerprint(address: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in address.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn read_index(path: &Path) -> BTreeMap<u64, u64> {
    let mut out = BTreeMap::new();
    let Ok(raw) = std::fs::read_to_string(path) else {
        return out;
    };
    for line in raw.lines() {
        let mut it = line.split_whitespace();
        let (Some(key), Some(height)) = (it.next(), it.next()) else {
            continue; // hand-edited or truncated: skip the line, keep the rest
        };
        let (Ok(key), Ok(height)) = (u64::from_str_radix(key, 16), height.parse::<u64>()) else {
            continue;
        };
        out.insert(key, height);
    }
    out
}

/// Earliest receive height recorded for `address`, if this machine has
/// already scanned that wallet.
pub fn indexed_restore_height(address: &str) -> Option<u64> {
    indexed_restore_height_in(&restore_index_path(), address)
}

fn indexed_restore_height_in(path: &Path, address: &str) -> Option<u64> {
    read_index(path).get(&fingerprint(address)).copied()
}

/// Record the earliest receive height for `address`, keeping the minimum
/// so a later restore can never start after the funds. Best effort: an
/// unwritable home directory must not stop a sync.
pub fn remember_restore_height(address: &str, height: u64) {
    let _ = remember_restore_height_in(&restore_index_path(), address, height);
}

fn remember_restore_height_in(path: &Path, address: &str, height: u64) -> std::io::Result<()> {
    let fp = fingerprint(address);
    let mut index = read_index(path);
    if index.get(&fp).is_some_and(|&known| known <= height) {
        return Ok(());
    }
    index.insert(fp, height);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut body = String::with_capacity(index.len() * 24);
    for (k, v) in &index {
        let _ = writeln!(body, "{k:016x} {v}");
    }
    // Write then rename: a crash mid-write must not leave a torn index.
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, body)?;
    chmod_600(&tmp);
    std::fs::rename(&tmp, path)
}

/// What the restore field held when it was not a plain height.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StartHint {
    /// Unix seconds of the first deposit.
    Date(u64),
    Txid([u8; 32]),
}

/// A parsed restore field: a height the wallet can use right away, or a
/// hint only a daemon can turn into one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RestoreStart {
    Height(u64),
    Hint(StartHint),
}

/// Accept a height, a date (`2021-05-04`, `2021-05`, `2021`) or the txid
/// of the first deposit — the three things a person actually knows.
pub fn parse_restore_start(s: &str) -> Result<RestoreStart, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("enter a height, a date (2021-05-04) or the first txid".to_string());
    }
    if s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        let mut txid = [0u8; 32];
        hex::decode_to_slice(s, &mut txid).map_err(|_| "bad txid".to_string())?;
        return Ok(RestoreStart::Hint(StartHint::Txid(txid)));
    }
    if s.chars().all(|c| c.is_ascii_digit()) {
        return s
            .parse::<u64>()
            .map(RestoreStart::Height)
            .map_err(|_| "restore height out of range".to_string());
    }
    match date_to_unix(s) {
        Some(ts) => Ok(RestoreStart::Hint(StartHint::Date(ts))),
        None => Err("restore height must be a block height, a date (2021-05-04) or a txid".into()),
    }
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

/// `YYYY-MM-DD` (or `YYYY-MM`, `YYYY`) as unix seconds, UTC midnight.
/// Hinnant's civil-date algorithm; no calendar crate is worth a dependency
/// for one function.
pub fn date_to_unix(s: &str) -> Option<u64> {
    let s = s.replace('/', "-");
    let parts: Vec<&str> = s.split('-').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let year: i64 = parts[0].parse().ok()?;
    if !(1970..=2100).contains(&year) {
        return None;
    }
    let month: u32 = if parts.len() > 1 {
        parts[1].parse().ok()?
    } else {
        1
    };
    let day: u32 = if parts.len() > 2 {
        parts[2].parse().ok()?
    } else {
        1
    };
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days).ok().map(|d| d * 86_400)
}

/// Owner-only mode for a file this app creates. A wallet file is
/// ciphertext but still broadcasts that it is a wallet; contacts and
/// the restore index are plaintext and say even more. Set perms
/// immediately after creation — best effort, never a reason to fail.
fn chmod_600(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// One block header's timestamp over plain JSON-RPC. The typed client's
/// `block_by_number` downloads the whole block, ~100x the bytes for the
/// single field this search needs.
async fn block_timestamp(ep: &crate::node_auth::Endpoint, height: u64) -> Result<u64, String> {
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": "0",
        "method": "get_block_header_by_height",
        "params": { "height": height },
    });
    let res = ep
        .post_json("json_rpc", &body)
        .await
        .map_err(|e| format!("header {height}: {e}"))?;
    if let Some(e) = res.get("error") {
        return Err(format!("header {height}: {e}"));
    }
    res.pointer("/result/block_header/timestamp")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| format!("header {height}: no timestamp"))
}

/// Height of the first block whose timestamp is at or after `ts`.
///
/// Binary search over block headers: ~23 small requests on mainnet and no
/// local chain data. A `ts` past the tip clamps to the tip.
pub async fn height_for_timestamp(daemon_url: &str, tip: u64, ts: u64) -> Result<u64, String> {
    if tip == 0 {
        return Err("no tip yet".to_string());
    }
    // An onion daemon is reachable through the loopback bridge only; the
    // endpoint carries the login that belongs to the original address.
    let ep = crate::node_auth::endpoint(daemon_url).await?;
    search_height(tip, ts, |h| {
        let ep = ep.clone();
        async move { block_timestamp(&ep, h).await }
    })
    .await
}

async fn search_height<F, Fut>(tip: u64, ts: u64, mut at: F) -> Result<u64, String>
where
    F: FnMut(u64) -> Fut,
    Fut: std::future::Future<Output = Result<u64, String>>,
{
    if at(tip).await? < ts {
        return Ok(tip);
    }
    let (mut lo, mut hi) = (0u64, tip);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if at(mid).await? >= ts {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    Ok(lo)
}

/// Height of a confirmed transaction, asked of the daemon directly:
/// `get_transactions` carries `block_height`, and the typed interface has
/// no "where is this tx" call. One POST, no chain data.
///
/// It is a *path* RPC: monerod does not dispatch `get_transactions`
/// through `/json_rpc` (it answers "Method not found"), so the body is
/// the params alone and the method lives in the path.
pub async fn height_of_transaction(daemon_url: &str, txid: &str) -> Result<u64, String> {
    transaction_chain_height(daemon_url, txid)
        .await?
        .ok_or_else(|| "transaction not found or not mined yet".to_string())
}

/// Ask the chain for a transaction's height, distinguishing "this node does
/// not have it" (`Ok(None)`) from "the question could not be answered"
/// (`Err`). Reconciliation must not drop a live row because a node hiccuped.
async fn transaction_chain_height(daemon_url: &str, txid: &str) -> Result<Option<u64>, String> {
    let hash = txid.trim().to_lowercase();
    let body = serde_json::json!({
        "txs_hashes": [hash],
    });
    let ep = crate::node_auth::endpoint(daemon_url).await?;
    let res = ep
        .post_json("get_transactions", &body)
        .await
        .map_err(|e| format!("get_transactions: {e}"))?;
    if let Some(e) = res.get("error") {
        return Err(format!("get_transactions: {e}"));
    }
    if let Some(status) = res.get("status").and_then(|s| s.as_str()) {
        if status != "OK" {
            return Err(format!("get_transactions: {status}"));
        }
    }
    if res
        .get("missed_tx")
        .and_then(|v| v.as_array())
        .is_some_and(|missed| missed.iter().any(|h| h.as_str() == Some(hash.as_str())))
    {
        return Ok(None);
    }
    let Some(tx) = res.pointer("/txs/0") else {
        return Ok(None);
    };
    if tx.get("in_pool").and_then(|v| v.as_bool()) == Some(true) {
        return Ok(None);
    }
    Ok(tx
        .get("block_height")
        .and_then(|v| v.as_u64())
        .filter(|h| *h > 0))
}

/// Wall-clock seconds since the epoch, used to date a pending
/// broadcast and to date the spend-cap window by front ends.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Turn whatever the restore field held into a height `tip`-capped.
/// Date answers are backed off by `RESTORE_MARGIN`; a txid is exact.
pub async fn resolve_restore_start(daemon_url: &str, hint: &str, tip: u64) -> Result<u64, String> {
    match parse_restore_start(hint)? {
        RestoreStart::Height(h) => Ok(h.min(tip)),
        RestoreStart::Hint(StartHint::Date(ts)) => Ok(height_for_timestamp(daemon_url, tip, ts)
            .await?
            .saturating_sub(RESTORE_MARGIN)),
        RestoreStart::Hint(StartHint::Txid(txid)) => {
            Ok(height_of_transaction(daemon_url, &hex::encode(txid))
                .await?
                .min(tip))
        }
    }
}

// --- history / outputs --------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EntryKind {
    In,
    Out,
}

#[derive(Clone)]
pub struct HistoryEntry {
    pub kind: EntryKind,
    pub height: u64,
    pub amount: u64,
    pub tx_hash: [u8; 32],
    pub label: String,
    /// The subaddress an incoming payment arrived on, as
    /// `(account, minor)`, or `None` for the main address. Derived from
    /// the outputs, so it is rebuilt on open rather than stored: the
    /// output itself already carries the index.
    pub subaddress: Option<(u32, u32)>,
    /// Block time in Unix seconds, from the header of the block the
    /// entry was scanned in. Zero means "not known": a file written
    /// before times were kept, so the screen must not render it as 1970.
    pub time: u64,
    /// Fee paid by a transaction this wallet built. `None` for incoming
    /// payments — the sender's fee is not on chain — and for sends that
    /// were recorded before fees were kept.
    pub fee: Option<u64>,
    /// The signed transaction, hex, as this wallet built it. Only a
    /// sender has this: the chain publishes no raw bytes for a payment
    /// that arrived here, and a wallet rebuilt from seed has nothing.
    pub hex: Option<String>,
    /// What the person wrote about this transaction. Kept apart from
    /// `label`, which the wallet fills in and which a rescan would
    /// otherwise overwrite: a note is the one field the chain cannot
    /// contradict.
    pub note: Option<String>,
}

/// One address's share of the balance: what the `holdings` list on the
/// receive screen shows, so a wallet whose subaddresses were handed out
/// by the CLI can be read without opening it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AddressBalance {
    /// `(account, minor)` of the subaddress, or `None` for the main
    /// address.
    pub subaddress: Option<(u32, u32)>,
    /// Unspent total sitting on this address.
    pub amount: u64,
}

impl AddressBalance {
    /// `sub 3`, `1/12`, or `main` — see [`sub_label`].
    pub fn label(&self) -> String {
        sub_label(self.subaddress)
    }
}

/// Name an address the way the screens do: `main`, `sub 3`, or `1/12`.
///
/// Account 0 is the only account this app hands addresses out from, so
/// its prefix is dropped rather than printed as `0/3`: the leading zero
/// reads like a version number and says nothing the pane has not already
/// said. The index itself is kept, because it is the same number
/// `monero-wallet-cli` prints and the one a receipt can be matched
/// against. Another account keeps the `account/index` form — there the
/// prefix is the only thing that distinguishes it.
pub fn sub_label(subaddress: Option<(u32, u32)>) -> String {
    match subaddress {
        None | Some((0, 0)) => "main".to_string(),
        Some((0, m)) => format!("sub {m}"),
        Some((a, m)) => format!("{a}/{m}"),
    }
}

/// The same name with a person's label after it: `sub 3 rent`.
///
/// The index stays in front of the label instead of being replaced by
/// it. The index is what `monero-wallet-cli` prints and what a receipt
/// can be matched against; a label alone would hide which of the two
/// `rent` addresses a payment went to. The main address takes no label —
/// there is only one of it, and `main` already names it.
pub fn sub_label_named(subaddress: Option<(u32, u32)>, name: Option<&str>) -> String {
    let base = sub_label(subaddress);
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) if !matches!(subaddress, None | Some((0, 0))) => format!("{base} {n}"),
        _ => base,
    }
}

/// Which address a send spends from.
///
/// `Aggregate` is the original wallet-wide behaviour: every unlocked
/// output is eligible and change comes back to the main address. An
/// `Address` restricts automatic selection (and explicit picks) to that
/// one address and returns change there, so a spend out of a subaddress
/// does not leak its remainder into the main address.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SendSource {
    #[default]
    Aggregate,
    /// `(account, minor)`; `(0, 0)` is the main address.
    Address(u32, u32),
}

impl SendSource {
    /// Parse a source written on the command line or in the send form:
    /// empty/`auto`/`all` is the aggregate wallet, `main`/`0`/`0/0` is
    /// the main address, `3` is account 0 subaddress 3, and `1/12` is
    /// account 1 subaddress 12. `sub 3` is accepted too.
    pub fn parse(spec: &str) -> Result<Self, String> {
        let trimmed = spec.trim();
        let s = trimmed
            .strip_prefix("sub ")
            .map(str::trim)
            .unwrap_or(trimmed);
        if s.is_empty() || s.eq_ignore_ascii_case("auto") || s.eq_ignore_ascii_case("all") {
            return Ok(Self::Aggregate);
        }
        if s.eq_ignore_ascii_case("main") {
            return Ok(Self::Address(0, 0));
        }
        if let Some((account, minor)) = s.split_once('/') {
            let account = account
                .trim()
                .parse::<u32>()
                .map_err(|_| format!("bad send source {spec:?}: expected account/minor"))?;
            let minor = minor
                .trim()
                .parse::<u32>()
                .map_err(|_| format!("bad send source {spec:?}: expected account/minor"))?;
            return Ok(Self::Address(account, minor));
        }
        let minor = s
            .parse::<u32>()
            .map_err(|_| format!("bad send source {spec:?}: expected main, N or account/minor"))?;
        Ok(Self::Address(0, minor))
    }

    /// The address as every screen names it: `all`, `main`, `sub 3`, or
    /// `1/12`.
    pub fn label(self) -> String {
        match self {
            Self::Aggregate => "all".to_string(),
            Self::Address(account, minor) => sub_label(Some((account, minor))),
        }
    }

    /// The chosen `(account, minor)`, or `None` for the aggregate wallet.
    pub fn address(self) -> Option<(u32, u32)> {
        match self {
            Self::Aggregate => None,
            Self::Address(account, minor) => Some((account, minor)),
        }
    }

    /// Whether an output on `tag` belongs to this source.
    pub fn matches_tag(self, tag: Option<(u32, u32)>) -> bool {
        match self {
            Self::Aggregate => true,
            Self::Address(0, 0) => tag.is_none() || tag == Some((0, 0)),
            Self::Address(account, minor) => tag == Some((account, minor)),
        }
    }

    /// The change output's subaddress index; `None` is the main address.
    fn change_index(self) -> Option<SubaddressIndex> {
        match self {
            Self::Aggregate | Self::Address(0, 0) => None,
            Self::Address(account, minor) => SubaddressIndex::new(account, minor),
        }
    }
}

#[derive(Clone)]
pub struct StoredOutput {
    pub output: WalletOutput,
    pub amount: u64,
    pub seen_height: u64,
    pub spent: bool,
    pub key_image: [u8; 32],
}

impl StoredOutput {
    /// The address this output sits on, as `(account, minor)`: `None` is
    /// the main address, which the output itself does not tag.
    pub fn subaddress_tag(&self) -> Option<(u32, u32)> {
        self.output.subaddress().map(|i| (i.account(), i.address()))
    }
}

/// The near-tip region of a two-phase scan: `[lo, done)` is scanned, and
/// `[restore_height, lo)` is not (yet). Both cursors only move up.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FastScan {
    pub lo: u64,
    pub done: u64,
}

/// Which part of the chain the next batch belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ScanPhase {
    /// First pass over the near-tip window, so a balance appears fast.
    Recent,
    /// Filling the gap between `restore_height` and the window.
    Backfill,
    /// One contiguous cursor from `restore_height`: nothing left behind.
    #[default]
    Plain,
}

impl ScanPhase {
    /// One word for the title bar: what the scan is doing right now.
    pub fn word(self) -> &'static str {
        match self {
            Self::Recent => "scanning recent",
            Self::Backfill => "backfilling",
            Self::Plain => "syncing",
        }
    }
}

pub struct OpenWallet {
    pub keys: Keys,
    pub network: Network,
    pub restore_height: u64,
    /// One past the highest block scanned contiguously from
    /// `restore_height`. With a near-tip pass in flight this stalls while
    /// `fast` advances, because the two regions must not overlap.
    pub scanned: u64,
    /// The near-tip pass, when one is in flight.
    pub fast: Option<FastScan>,
    /// The restore field as typed when it was a date or a txid. Kept in
    /// the file so the height can be resolved on the next daemon connect
    /// (a restore has no daemon to ask yet). Empty means "no hint".
    pub start_hint: String,
    /// Set for a wallet generated here while no tip was known yet: the
    /// first block that can hold its funds is the one after the tip, and
    /// only a daemon can say what that is. Cleared once it is applied.
    pub start_at_tip: bool,
    /// Subaddress coverage the scan is meant to have: `subaddress_accounts`
    /// accounts (0..) and minor indices 0..=`subaddress_lookahead`. Zero
    /// for both means the cursor was moved by a build that only scanned
    /// the main address, so it is rewound once on open to re-read the
    /// chain with subaddresses.
    pub subaddress_lookahead: u32,
    pub subaddress_accounts: u32,
    /// Currently selected account index (0 = primary account).
    pub active_account: u32,
    /// Next subaddress minor index to hand out on account 0. Issued in
    /// order and kept in the file, so a payer given `0/3` is never given
    /// it again, even after a restart. 1 or 0 both mean "none issued
    /// yet": [`OpenWallet::new_subaddress`] never hands out `0/0`, which
    /// is the main address.
    pub subaddress_cursor: u32,
    /// Bumped whenever the cursor is moved by something other than the
    /// scan that planned a batch: a `/rescan`, a widened subaddress
    /// range. A batch carries the number it was planned under, so one
    /// fetched before the move is dropped instead of applied.
    pub epoch: u64,
    /// What the scanner actually holds keys for. A subset of the coverage
    /// above until the next [`OpenWallet::prepare_scan`]: deriving a key
    /// pair per subaddress is the cost of registering, and opening a
    /// wallet is not a reason to pay it.
    registered: (u32, u32),
    pub scanner: Scanner,
    pub outputs: Vec<StoredOutput>,
    pub seen_keys: HashSet<[u8; 32]>,
    pub key_images: HashMap<[u8; 32], usize>,
    pub history: Vec<HistoryEntry>,
    /// Names given to subaddresses, keyed by `(account, minor)`. Kept
    /// apart from the addresses themselves, which are derived from the
    /// seed: a label is a note-to-self, and losing it must never make a
    /// payment address unspendable.
    pub labels: HashMap<(u32, u32), String>,
    /// Key images the person has frozen. A frozen output is never picked
    /// automatically, never swept, and cannot fund a send until it is
    /// thawed. Keyed by key image rather than by index because a rescan
    /// renumbers the outputs, while a key image is derived from the
    /// output itself and therefore stable.
    pub frozen: HashSet<[u8; 32]>,
    /// Names given to individual coins, keyed by key image for the same
    /// reason freezes are: a rescan renumbers the output list, while the
    /// coin a name belongs to does not move. A name is a note-to-self
    /// and never affects what an output is or how it is spent.
    pub output_labels: HashMap<[u8; 32], String>,
    /// Per-transaction secret keys, keyed by txid. Only a transaction this
    /// wallet built has one: it is what turns "I paid you" into a proof
    /// someone else can check without seeing the wallet.
    pub tx_keys: HashMap<[u8; 32], [u8; 32]>,
    /// Account indices hidden by the user via `/account delete`.
    /// Account 0 (primary) is never deleted. Switching back to an account
    /// index un-deletes it.
    pub deleted_accounts: HashSet<u32>,
    /// Recent swap orders for this wallet, encrypted at rest inside `.xmrw`.
    /// Deliberately omits deposit and payout addresses.
    pub swap_history: Vec<crate::swap::SavedOrder>,
    pub file: PathBuf,
    pub password: Zeroizing<String>,
    /// Exclusive lock on `<file>.lock`, held by [`open_locked`] for as
    /// long as this handle lives. Advisory: it stops a second instance
    /// from saving over the same file, which is what an orphan left by
    /// a dead terminal would do on the next launch.
    lock: Option<std::fs::File>,
    /// Cached Argon2id-derived key for the current password and KDF
    /// parameters so routine saves (e.g. scan checkpoints) reuse it with
    /// a fresh ChaCha20Poly1305 nonce instead of re-running Argon2id.
    cached_kdf: std::sync::Mutex<Option<CachedKdfKey>>,
}

struct CachedKdfKey {
    password: Zeroizing<String>,
    salt: [u8; 16],
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
    key: Zeroizing<[u8; 32]>,
}

impl Drop for OpenWallet {
    fn drop(&mut self) {
        for key in self.tx_keys.values_mut() {
            key.zeroize();
        }
    }
}

include!("mod_parts/01.rs");

include!("mod_parts/02.rs");

include!("mod_parts/03.rs");

include!("mod_parts/04.rs");

include!("mod_parts/05.rs");

include!("mod_parts/06.rs");

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
