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

impl OpenWallet {
    /// Anchor a new or restored wallet at `height`, clearing any pending
    /// start-at-tip flag, restore hint, or two-phase fast-scan state so the
    /// scan invariant stays consistent across all callers.
    pub fn apply_start_height(&mut self, height: u64) {
        self.restore_height = height;
        self.scanned = height;
        self.fast = None;
        self.start_at_tip = false;
        self.start_hint.clear();
    }

    pub fn new(keys: Keys, network: Network, restore_height: u64) -> Self {
        let scanner = Scanner::new(keys.view_pair());
        Self {
            keys,
            network,
            restore_height,
            scanned: restore_height,
            fast: None,
            start_hint: String::new(),
            start_at_tip: false,
            subaddress_lookahead: SUBADDRESS_LOOKAHEAD,
            subaddress_accounts: SUBADDRESS_ACCOUNTS,
            active_account: 0,
            subaddress_cursor: 1,
            epoch: 0,
            registered: (0, 0),
            scanner,
            outputs: vec![],
            seen_keys: HashSet::new(),
            key_images: HashMap::new(),
            history: vec![],
            labels: HashMap::new(),
            frozen: HashSet::new(),
            output_labels: HashMap::new(),
            tx_keys: HashMap::new(),
            deleted_accounts: HashSet::new(),
            swap_history: Vec::new(),
            file: PathBuf::new(),
            password: Zeroizing::new(String::new()),
            lock: None,
            cached_kdf: std::sync::Mutex::new(None),
        }
    }

    /// A wallet generated on this machine. Nobody can have paid it before
    /// it existed, so every block up to and including `tip` is certain to
    /// be empty for it: the scan starts at `tip + 1` instead of replaying
    /// the chain. `tip == 0` means no daemon has answered yet, which is a
    /// fact about the connection rather than the wallet — it is kept in
    /// the file so the first connect fills the height in rather than
    /// letting the scan default to genesis.
    pub fn new_at_tip(keys: Keys, network: Network, tip: u64) -> Self {
        let mut w = Self::new(keys, network, tip.saturating_add(1));
        if tip == 0 {
            // No tip yet: leave the cursor at zero, but say why, so the
            // first connect replaces it before a single block is fetched.
            w.restore_height = 0;
            w.scanned = 0;
            w.start_at_tip = true;
        }
        w
    }

    pub fn address(&self) -> String {
        self.keys.main_address(self.network)
    }

    /// Base address for `account` (account 0 is the primary address; account N > 0
    /// is subaddress `(N, 0)`).
    pub fn account_address(&self, account: u32) -> String {
        if account == 0 {
            self.address()
        } else {
            self.address_for(Some((account, 0)))
                .unwrap_or_else(|| self.address())
        }
    }

    /// Optional user label for `account`, stored under `(account, 0)` in `labels`.
    pub fn account_label(&self, account: u32) -> Option<&str> {
        self.labels.get(&(account, 0)).map(String::as_str)
    }

    /// Set or clear the label for `account`.
    pub fn set_account_label(&mut self, account: u32, label: &str) {
        let trimmed = label.trim();
        if trimmed.is_empty() {
            self.labels.remove(&(account, 0));
        } else {
            self.labels.insert((account, 0), trimmed.to_string());
        }
    }

    /// Highest account index currently known (active, labeled, or seen on chain).
    pub fn max_account(&self) -> u32 {
        let labeled = self.labels.keys().map(|(a, _)| *a).max().unwrap_or(0);
        let used = self
            .outputs
            .iter()
            .filter_map(|o| o.output.subaddress().map(|s| s.account()))
            .max()
            .unwrap_or(0);
        self.active_account.max(labeled).max(used)
    }

    /// Switch to `account`, widening scanner coverage if needed.
    pub fn switch_account(&mut self, account: u32) {
        self.deleted_accounts.remove(&account);
        self.active_account = account;
        if let Some(next_account) = account
            .checked_add(1)
            .filter(|n| *n > self.subaddress_accounts)
        {
            self.subaddress_accounts = next_account;
            if register_subaddresses(
                &mut self.scanner,
                self.registered,
                self.subaddress_accounts,
                self.subaddress_lookahead,
            ) {
                self.registered = (self.subaddress_accounts, self.subaddress_lookahead);
            }
        }
    }

    /// Visible account indices in ascending order (always includes `#0`).
    pub fn accounts(&self) -> Vec<u32> {
        (0..=self.max_account())
            .filter(|a| *a == 0 || !self.deleted_accounts.contains(a))
            .collect()
    }

    /// Delete (hide and clear labels for) `account`.
    ///
    /// Primary account `#0` and accounts with an unspent balance cannot be
    /// deleted. If `account` is currently active, switches back to `#0`.
    pub fn delete_account(&mut self, account: u32) -> Result<(), String> {
        if account == 0 {
            return Err("cannot delete primary account #0".to_string());
        }
        if self.account_balance(account) > 0 {
            return Err(format!(
                "account #{account} still has a balance — sweep or move funds first"
            ));
        }
        self.labels.retain(|&(a, _), _| a != account);
        self.deleted_accounts.insert(account);
        if self.active_account == account {
            self.active_account = 0;
        }
        Ok(())
    }

    /// Create a new account at `max_account() + 1`, optionally label it, and
    /// switch `active_account` to it.
    pub fn create_account(&mut self, label: Option<&str>) -> u32 {
        let next = self.max_account().saturating_add(1);
        self.switch_account(next);
        if let Some(l) = label {
            self.set_account_label(next, l);
        }
        next
    }

    /// Unspent balance belonging to `account` (piconero).
    pub fn account_balance(&self, account: u32) -> u64 {
        self.outputs
            .iter()
            .filter(|o| {
                !o.spent && o.output.subaddress().map(|s| s.account()).unwrap_or(0) == account
            })
            .map(|o| o.amount)
            .fold(0u64, u64::saturating_add)
    }

    /// Unlocked unspent balance belonging to `account` at `tip` (piconero).
    pub fn account_unlocked(&self, account: u32, tip: u64) -> u64 {
        self.outputs
            .iter()
            .filter(|o| {
                !o.spent
                    && o.output.subaddress().map(|s| s.account()).unwrap_or(0) == account
                    && tip.saturating_sub(o.seen_height) >= 10
            })
            .map(|o| o.amount)
            .fold(0u64, u64::saturating_add)
    }

    /// The address a `(account, minor)` index names, or `None` when it is
    /// not a subaddress this wallet can derive. The history screen shows
    /// the string because `1/12` is not something anyone can paste into
    /// an exchange.
    pub fn address_for(&self, subaddress: Option<(u32, u32)>) -> Option<String> {
        match subaddress {
            None => Some(self.address()),
            Some((account, minor)) => SubaddressIndex::new(account, minor).map(|index| {
                self.keys
                    .view_pair()
                    .subaddress(self.network, index)
                    .to_string()
            }),
        }
    }

    /// How many subaddresses have been handed out. Zero is a wallet that
    /// still only has its main address to offer.
    pub fn issued_subaddresses(&self) -> u32 {
        self.subaddress_cursor.saturating_sub(1)
    }

    /// The `(account, minor)` of the most recently handed-out subaddress,
    /// or None when there is none.
    pub fn last_subaddress(&self) -> Option<(u32, u32)> {
        (self.issued_subaddresses() > 0).then(|| (0, self.issued_subaddresses()))
    }

    /// The highest account-0 index the chain already shows. History keeps
    /// the tag of every receipt, so this covers addresses this app never
    /// issued — ones a CLI wallet handed out, and ones paid before the
    /// receive pane existed.
    fn highest_used_subaddress(&self) -> u32 {
        self.history
            .iter()
            .filter_map(|h| h.subaddress)
            .filter(|(account, _)| *account == 0)
            .map(|(_, minor)| minor)
            .max()
            .unwrap_or(0)
    }

    /// Every subaddress the receive pane can show: the ones handed out,
    /// and the ones already in use on chain. Existing addresses are
    /// reachable so one can be handed to someone again instead of a new
    /// one being minted beside it.
    pub fn known_subaddresses(&self) -> u32 {
        self.issued_subaddresses()
            .max(self.highest_used_subaddress())
    }

    /// Refuse a send source the scan does not cover: spending from an
    /// unscanned subaddress would silently ignore its outputs.
    pub fn validate_send_source(&self, source: SendSource) -> Result<(), String> {
        let SendSource::Address(account, minor) = source else {
            return Ok(());
        };
        if (account, minor) == (0, 0) {
            return Ok(());
        }
        if SubaddressIndex::new(account, minor).is_none() {
            return Err(format!("{} is not a spendable address", source.label()));
        }
        if account >= self.subaddress_accounts || minor > self.subaddress_lookahead {
            return Err(format!(
                "{} is outside the scanned range (accounts 0..{}, subaddresses up to {})",
                source.label(),
                self.subaddress_accounts,
                self.subaddress_lookahead
            ));
        }
        Ok(())
    }

    /// The name this wallet has for an address, if any.
    ///
    /// Looked up rather than folded into the stored index, because every
    /// screen builds its rows from `(account, minor)` alone and a label
    /// is only ever decoration on top of one.
    pub fn label_of(&self, subaddress: Option<(u32, u32)>) -> Option<&str> {
        subaddress
            .and_then(|i| self.labels.get(&i))
            .map(String::as_str)
    }

    /// Whether this output may not be spent. The set holds key images,
    /// so it survives a rescan that renumbers the output list.
    pub fn is_frozen(&self, key_image: &[u8; 32]) -> bool {
        self.frozen.contains(key_image)
    }

    /// Freeze or thaw one output. Returns whether the state changed, so a
    /// caller only rewrites the file when there is something to write.
    pub fn set_frozen(&mut self, key_image: [u8; 32], frozen: bool) -> bool {
        if frozen {
            self.frozen.insert(key_image)
        } else {
            self.frozen.remove(&key_image)
        }
    }

    /// The tx key for a transaction this wallet built, hex, for the detail
    /// screen and the proof line. `None` for incoming payments: only the
    /// sender knows the key.
    pub fn tx_key_hex(&self, tx_hash: &[u8; 32]) -> Option<String> {
        self.tx_keys.get(tx_hash).map(hex::encode)
    }

    /// The name this wallet has for one coin, if any.
    pub fn output_label(&self, key_image: &[u8; 32]) -> Option<&str> {
        self.output_labels.get(key_image).map(String::as_str)
    }

    /// Name one coin, or clear its name with an empty string. The same
    /// rules as a subaddress name: the text is painted into a table row,
    /// so it is trimmed, must fit, and may not contain control characters.
    pub fn set_output_label(&mut self, key_image: [u8; 32], name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            self.output_labels.remove(&key_image);
            return Ok(());
        }
        if name.chars().any(char::is_control) {
            return Err("a name cannot contain control characters".to_string());
        }
        if name.chars().count() > LABEL_MAX {
            return Err(format!("a name is at most {LABEL_MAX} characters"));
        }
        self.output_labels.insert(key_image, name.to_string());
        Ok(())
    }

    /// What the frozen outputs are worth in total, unspent only.
    pub fn frozen_balance(&self) -> u64 {
        self.outputs
            .iter()
            .filter(|o| !o.spent && self.is_frozen(&o.key_image))
            .map(|o| o.amount)
            .fold(0u64, u64::saturating_add)
    }

    /// Name a subaddress, or clear its name with an empty string.
    ///
    /// Whitespace is trimmed and control characters are refused: a name
    /// is painted into a table row, and a newline or an escape sequence
    /// would either break the row or drive the terminal. The main address
    /// is refused because it already has the only name it can have.
    pub fn set_label(&mut self, subaddress: Option<(u32, u32)>, name: &str) -> Result<(), String> {
        let Some(index) = subaddress.filter(|(a, m)| (*a, *m) != (0, 0)) else {
            return Err("only subaddresses take a name".to_string());
        };
        let name = name.trim();
        if name.is_empty() {
            self.labels.remove(&index);
            return Ok(());
        }
        if name.chars().any(char::is_control) {
            return Err("a name cannot contain control characters".to_string());
        }
        if name.chars().count() > LABEL_MAX {
            return Err(format!("a name is at most {LABEL_MAX} characters"));
        }
        self.labels.insert(index, name.to_string());
        Ok(())
    }

    /// Hand out the next subaddress on account 0 and remember it.
    ///
    /// The address is derived, not stored: this only moves the cursor, so
    /// the caller can show `address_for(Some(index))` at once. Indices run
    /// in order from 1, and the cursor is saved with the wallet — which is
    /// what makes "next" mean something after a restart.
    ///
    /// A new index is normally covered by the scan already (the lookahead
    /// is 200 deep), but past the edge the range has to grow and the chain
    /// be read again: a payment to an address handed out a moment ago must
    /// not be invisible. That rewind is the one costly case, and it is the
    /// same one a used index at the edge already causes.
    pub fn new_subaddress(&mut self) -> (u32, u32) {
        // Never hand out an index the chain already shows — even one a CLI
        // wallet used before this app existed. Two payers on one address is
        // the thing a subaddress prevents.
        let used = self.highest_used_subaddress();
        let minor = self.subaddress_cursor.max(used.saturating_add(1)).max(1);
        self.subaddress_cursor = minor.saturating_add(1);
        if minor > self.subaddress_lookahead {
            self.subaddress_lookahead = minor.saturating_add(SUBADDRESS_LOOKAHEAD);
            self.epoch += 1;
            self.scanned = self.restore_height;
            self.fast = None;
        }
        (0, minor)
    }

    pub fn balance(&self) -> u64 {
        self.outputs
            .iter()
            .filter(|o| !o.spent)
            .map(|o| o.amount)
            .fold(0u64, u64::saturating_add)
    }

    pub fn unlocked_balance(&self, tip: u64) -> u64 {
        self.outputs
            .iter()
            .filter(|o| !o.spent && o.seen_height + UNLOCK_WINDOW <= tip)
            .map(|o| o.amount)
            .fold(0u64, u64::saturating_add)
    }

    /// Unspent balance per address, biggest holding first, main address
    /// always present.
    ///
    /// Addresses with nothing on them are left out: the scan covers
    /// thousands of subaddresses, and a list of those would be a page of
    /// zeros. The amounts add up to [`OpenWallet::balance`] — this is a
    /// different cut of the same outputs, not a different count.
    pub fn address_balances(&self) -> Vec<AddressBalance> {
        fold_balances(self.outputs.iter().map(|o| {
            (
                o.output.subaddress().map(|i| (i.account(), i.address())),
                o.amount,
                o.spent,
            )
        }))
    }

    /// Distinct block heights in the history that have no time yet, which
    /// is every entry of a file written before times were kept. Capped so
    /// one call is a handful of block fetches, not a thousand.
    pub fn heights_needing_time(&self, max: usize) -> Vec<u64> {
        // Height 0 is a send that is still pending, not a block: asking a
        // node for block 0 would date it with the genesis timestamp.
        let mut heights: Vec<u64> = self
            .history
            .iter()
            .filter(|h| h.time == 0 && h.height > 0)
            .map(|h| h.height)
            .collect();
        heights.sort_unstable();
        heights.dedup();
        heights.truncate(max);
        heights
    }

    /// Set the times of the entries still missing one. Returns how many
    /// changed, so a caller knows whether the file is worth rewriting.
    pub fn apply_times(&mut self, times: &[(u64, u64)]) -> usize {
        let mut changed = 0;
        for entry in self
            .history
            .iter_mut()
            .filter(|e| e.time == 0 && e.height > 0)
        {
            if let Some(&(_, time)) = times.iter().find(|(h, _)| *h == entry.height) {
                entry.time = time;
                changed += 1;
            }
        }
        changed
    }

    /// True while an unscanned gap sits below the near-tip window: the
    /// balance may be missing old outputs, and a spend of one of them
    /// cannot be seen yet — so it is a lower *and upper* bound, not a
    /// balance.
    pub fn is_partial(&self) -> bool {
        self.fast.is_some_and(|f| self.scanned < f.lo)
    }

    /// Which region the next batch would come from.
    pub fn phase(&self, tip: u64) -> ScanPhase {
        match self.fast {
            None => ScanPhase::Plain,
            Some(f) if f.done <= tip => ScanPhase::Recent,
            Some(_) => ScanPhase::Backfill,
        }
    }

    /// `(done, total)` blocks since `restore_height`, both regions
    /// counted: how much of the whole chain restore is finished.
    pub fn scan_progress(&self, tip: u64) -> (u64, u64) {
        let done = self.scanned.saturating_sub(self.restore_height)
            + self.fast.map_or(0, |f| f.done.saturating_sub(f.lo));
        let total = tip.saturating_add(1).saturating_sub(self.restore_height);
        (done.min(total), total)
    }

    /// `(done, total)` within the region being scanned right now. A
    /// percent of the whole chain would sit at 0% for the entire
    /// near-tip pass, which reads as a hung sync; this one moves.
    pub fn phase_progress(&self, tip: u64) -> (u64, u64) {
        let top = tip.saturating_add(1);
        match self.fast {
            Some(f) if f.done <= tip => (f.done.saturating_sub(f.lo), top.saturating_sub(f.lo)),
            Some(f) => (
                self.scanned.saturating_sub(self.restore_height),
                f.lo.saturating_sub(self.restore_height),
            ),
            None => (
                self.scanned.saturating_sub(self.restore_height),
                top.saturating_sub(self.restore_height),
            ),
        }
    }

    /// Point the scan at `height` and read forward from there again.
    ///
    /// Existing outputs and history are kept: ingest de-duplicates by
    /// output key, so a rescan costs time, not a balance. Used when a
    /// payment is known to be invisible for some other reason — a
    /// subaddress range that has since widened, a restore height that
    /// turned out too late.
    pub fn rescan_from(&mut self, height: u64) {
        self.restore_height = height;
        self.scanned = height;
        self.fast = None;
        self.start_hint.clear();
        self.start_at_tip = false;
        self.epoch += 1;
    }

    /// Register the subaddresses the coverage promises, if this process
    /// has not done it yet. Called at the top of every batch so no scan
    /// path (TUI, headless session, agent) can forget to.
    pub fn prepare_scan(&mut self) {
        let (accounts, minors) = (self.subaddress_accounts, self.subaddress_lookahead);
        if register_subaddresses(&mut self.scanner, self.registered, accounts, minors) {
            self.registered = (accounts, minors);
        }
    }

    /// Grow the coverage to keep a full lookahead past the highest
    /// subaddress the chain has used. Returns true when it grew: blocks
    /// already scanned were read with fewer keys registered, so the
    /// caller has to rewind its cursor and read them again.
    pub fn widen_subaddresses(&mut self) -> bool {
        let mut used_account = 0;
        let mut used_minor = 0;
        for o in &self.outputs {
            if let Some(i) = o.output.subaddress() {
                used_account = used_account.max(i.account());
                used_minor = used_minor.max(i.address());
            }
        }
        let Some((accounts, minors)) = widened_range(
            used_account,
            used_minor,
            self.subaddress_accounts,
            self.subaddress_lookahead,
        ) else {
            return false;
        };
        self.subaddress_accounts = accounts;
        self.subaddress_lookahead = minors;
        self.epoch += 1;
        true
    }

    /// Ingest freshly scanned outputs (burning-bug duplicates skipped).
    ///
    /// Returns what the payments are worth and how many *payments* that
    /// is: change from a spend of ours is stored as an output but is not
    /// income, and several outputs of one transaction are one payment.
    /// The count is not enough to tell someone they were paid anyway: a
    /// batch of one output can be a dust attack or a month of mining, and
    /// the amount is what the screen says.
    pub fn ingest(&mut self, found: Vec<(WalletOutput, u64)>, time: u64) -> (u64, usize) {
        // A transaction this wallet spent from already has an outgoing
        // row, so its remaining outputs are change coming back, not a
        // payment received: storing the output keeps the balance right,
        // but announcing it would read as money arriving. And a payment
        // that lands in several outputs is still one payment, so its
        // rows are summed rather than listed once per output.
        let spent: HashSet<[u8; 32]> = self
            .history
            .iter()
            .filter(|h| h.kind == EntryKind::Out)
            .map(|h| h.tx_hash)
            .collect();
        let mut rows: HashMap<([u8; 32], u64), usize> = self
            .history
            .iter()
            .enumerate()
            .filter(|(_, h)| h.kind == EntryKind::In)
            .map(|(i, h)| ((h.tx_hash, h.height), i))
            .collect();
        let mut received = 0u64;
        let mut counted = 0usize;
        for (output, height) in found {
            let key = output.key().compress().to_bytes();
            if !self.seen_keys.insert(key) {
                continue; // burning-bug duplicate: unspendable, skip
            }
            let amount = output.commitment().amount;
            let tx_hash = output.transaction();
            let subaddress = output.subaddress().map(|i| (i.account(), i.address()));
            let ki = key_image(&self.keys, &output);
            let idx = self.outputs.len();
            self.key_images.insert(ki, idx);
            self.outputs.push(StoredOutput {
                output,
                amount,
                seen_height: height,
                spent: false,
                key_image: ki,
            });
            if spent.contains(&tx_hash) {
                continue;
            }
            received += amount;
            if let Some(&i) = rows.get(&(tx_hash, height)) {
                let h = &mut self.history[i];
                h.amount = h.amount.saturating_add(amount);
                if h.subaddress != subaddress {
                    h.subaddress = None;
                }
                continue;
            }
            rows.insert((tx_hash, height), self.history.len());
            self.history.push(HistoryEntry {
                kind: EntryKind::In,
                height,
                amount,
                tx_hash,
                label: "received".to_string(),
                subaddress,
                time,
                fee: None,
                hex: None,
                note: None,
            });
            counted += 1;
        }
        (received, counted)
    }

    /// Complete a send this wallet broadcast but has not seen mined.
    ///
    /// A send is recorded at height 0 when it is published, because the
    /// tip it was built against is not the block that mines it. This is
    /// the event that makes it real: the hash is exact, so a transaction
    /// that merely spends the same inputs cannot confirm it. A send that
    /// never gets mined stays pending instead of aging into a confirmation
    /// count it never earned.
    fn confirm_pending(&mut self, hashes: &[[u8; 32]], height: u64, time: u64) -> usize {
        let mut n = 0;
        for entry in self.history.iter_mut().filter(|h| h.height == 0) {
            if hashes.contains(&entry.tx_hash) {
                entry.height = height;
                entry.time = time;
                n += 1;
            }
        }
        n
    }

    /// Mark our outputs spent by key image (detects spends incl. restores).
    ///
    /// One transaction is one row: a spend that draws on two of our
    /// outputs is not two transfers. The row carries the *spending*
    /// transaction's hash, so its date and figures are the transaction it
    /// names — the funding hash made a send look like the payment that
    /// paid for it. `change` is what that transaction returned to this
    /// wallet and `fee` what it paid the network; neither left as a
    /// payment, so neither is part of the amount. Keeping the fee for the
    /// row also makes a scanned spend agree with one recorded at
    /// broadcast: recipients in `amount`, fee in `fee`.
    pub fn mark_spent_images(
        &mut self,
        images: &[[u8; 32]],
        height: u64,
        time: u64,
        tx_hash: [u8; 32],
        change: u64,
        fee: u64,
    ) -> u64 {
        // The row exists already — normally a send recorded at broadcast
        // that has just been mined — so the scan has nothing to add. But
        // an input can also have been marked spent by a pending send that
        // was later dropped, and the transaction that really spent it
        // still deserves a row.
        if self
            .history
            .iter()
            .any(|h| h.kind == EntryKind::Out && h.tx_hash == tx_hash)
        {
            return 0;
        }
        let mut spent = 0u64;
        let mut tags = vec![];
        for img in images {
            if let Some(&idx) = self.key_images.get(img) {
                if !self.outputs[idx].spent {
                    self.outputs[idx].spent = true;
                }
                spent = spent.saturating_add(self.outputs[idx].amount);
                tags.push(self.outputs[idx].subaddress_tag());
            }
        }
        let Some(first) = tags.first().copied() else {
            return 0;
        };
        // A spend from several subaddresses has no single source, so the
        // row falls back to `main` rather than naming one of them.
        let subaddress = if tags.iter().all(|t| *t == first) {
            first
        } else {
            None
        };
        let amount = spent.saturating_sub(change).saturating_sub(fee);
        self.history.push(HistoryEntry {
            kind: EntryKind::Out,
            height,
            amount,
            tx_hash,
            label: "spent".to_string(),
            subaddress,
            time,
            fee: Some(fee),
            hex: None,
            note: None,
        });
        amount
    }

    /// Attach a note to a transaction, by hex hash. An empty (or blank)
    /// note clears it. Returns false when nothing carries that hash, so a
    /// typo reports itself instead of silently writing nowhere.
    ///
    /// The cap is counted in characters, not bytes: a note is prose, and
    /// splitting a multi-byte character to hit a byte budget would store
    /// mojibake in a file that outlives this process.
    pub fn set_note(&mut self, tx_hash_hex: &str, text: &str) -> bool {
        let Ok(bytes) = hex::decode(tx_hash_hex.trim()) else {
            return false;
        };
        let Ok(hash) = <[u8; 32]>::try_from(bytes.as_slice()) else {
            return false;
        };
        let Some(entry) = self.history.iter_mut().find(|h| h.tx_hash == hash) else {
            return false;
        };
        let text = text.trim();
        entry.note = if text.is_empty() {
            None
        } else {
            Some(text.chars().take(NOTE_MAX).collect())
        };
        true
    }
}

/// Block times dated per pass: enough to chip away at an old history
/// without turning one sync into a chain of hundreds of fetches.
pub const TIME_BACKFILL_MAX: usize = 16;

impl OpenWallet {
    /// Outgoing rows written before fees were kept carry the fee inside
    /// `amount`. Only the chain can say how much of that was the fee, so
    /// this names the transactions still to ask about, deduplicated and
    /// `max` at a time.
    pub fn outgoing_needing_fee(&self, max: usize) -> Vec<[u8; 32]> {
        let mut hashes: Vec<[u8; 32]> = self
            .history
            .iter()
            .filter(|h| h.kind == EntryKind::Out && h.fee.is_none() && h.height > 0)
            .map(|h| h.tx_hash)
            .collect();
        hashes.sort_unstable();
        hashes.dedup();
        hashes.truncate(max);
        hashes
    }

    /// Split a fee out of an old outgoing amount.
    ///
    /// Those rows recorded `inputs - change`, which is the recipients
    /// plus the fee; the corrected figure is what a send records at
    /// broadcast. Entries already carrying a fee are left alone, so this
    /// is safe to run again after an interrupted repair.
    pub fn apply_fees(&mut self, fees: &[([u8; 32], u64)]) -> usize {
        let mut changed = 0;
        for entry in self
            .history
            .iter_mut()
            .filter(|h| h.kind == EntryKind::Out && h.fee.is_none() && h.height > 0)
        {
            if let Some(&(_, fee)) = fees.iter().find(|(hash, _)| *hash == entry.tx_hash) {
                // A pre-RingCT transaction has no fee field; it also cannot
                // spend this wallet's CLSAG outputs, so leave the row as it is.
                if fee == 0 {
                    continue;
                }
                entry.amount = entry.amount.saturating_sub(fee);
                entry.fee = Some(fee);
                changed += 1;
            }
        }
        changed
    }
}

/// Outgoing rows repaired per pass, like [`TIME_BACKFILL_MAX`]: enough to
/// make progress on an old file without a sync spent entirely on fetches.
pub const FEE_BACKFILL_MAX: usize = 64;

/// Ask the daemon what each transaction paid in fees.
///
/// Pruned transactions are enough — the fee lives in the RingCT base — and
/// the hashes are the wallet's own, so this is one small batch rather than
/// a block download.
pub async fn fetch_fees(
    daemon: &Daemon,
    hashes: &[[u8; 32]],
) -> Result<Vec<([u8; 32], u64)>, String> {
    if hashes.is_empty() {
        return Ok(vec![]);
    }
    // The validated interface checks each transaction hashes to what was
    // asked for, which matters before an amount is changed on its word.
    let txs = ProvidesTransactions::pruned_transactions(daemon, hashes)
        .await
        .map_err(|e| format!("transaction fees: {e}"))?;
    let mut fees = Vec::with_capacity(txs.len());
    for (hash, tx) in hashes.iter().zip(txs) {
        let fee = match tx {
            Transaction::V2 {
                proofs: Some(proofs),
                ..
            } => proofs.base.fee,
            _ => 0,
        };
        if fee > 0 {
            fees.push((*hash, fee));
        }
    }
    Ok(fees)
}

/// Split fees out of outgoing history rows recorded before fees were kept.
///
/// One batch of `max` transactions per call, best-effort: a repair must not
/// hold up a sync that otherwise works.
pub async fn backfill_fees(
    daemon: &Daemon,
    wallet: &mut OpenWallet,
    max: usize,
) -> Result<usize, String> {
    let hashes = wallet.outgoing_needing_fee(max);
    if hashes.is_empty() {
        return Ok(0);
    }
    let fees = fetch_fees(daemon, &hashes).await?;
    Ok(wallet.apply_fees(&fees))
}

/// A transaction as the outgoing-history repair needs it: the transaction
/// hash that should name the row, what it spent, and what it paid.
#[derive(Clone, Debug)]
pub struct BlockSpend {
    pub hash: [u8; 32],
    pub fee: u64,
    pub images: Vec<[u8; 32]>,
}

/// Did this wallet have an output from `hash` before `height`?
///
/// That is the signature of a row written by an old build: it named the
/// transaction that funded a spent output, not the transaction that spent
/// it. A real spending transaction's own change appears in the spending
/// block, never earlier, so it cannot be mistaken for this.
fn funded_before(
    mut funding: impl Iterator<Item = ([u8; 32], u64)>,
    hash: [u8; 32],
    height: u64,
) -> bool {
    funding.any(|(funded, seen)| funded == hash && seen < height)
}

impl OpenWallet {
    /// Heights holding outgoing rows from an old build, one row per spent
    /// input, named after the funding transaction. The funding output is
    /// local evidence: it predates the block the row calls its own.
    pub fn outgoing_repair_heights(&self, max: usize) -> Vec<u64> {
        let mut heights: Vec<u64> = self
            .history
            .iter()
            .filter(|h| h.kind == EntryKind::Out && h.height > 0)
            .filter(|h| {
                funded_before(
                    self.outputs
                        .iter()
                        .map(|o| (o.output.transaction(), o.seen_height)),
                    h.tx_hash,
                    h.height,
                )
            })
            .map(|h| h.height)
            .collect();
        heights.sort_unstable();
        heights.dedup();
        heights.truncate(max);
        heights
    }

    /// Rewrite old outgoing rows from the transactions that actually spent
    /// the coins. Each block is asked for once; rows that cannot be matched
    /// are left alone so a node that lacks the block cannot lose history.
    pub fn apply_outgoing_repairs(&mut self, blocks: &[(u64, Vec<BlockSpend>)]) -> usize {
        // Snapshot the ownership facts before history is borrowed mutably:
        // each key image says which of our outputs it spends and what that
        // output was funded by.
        let mut by_image: HashMap<[u8; 32], (u64, [u8; 32])> =
            HashMap::with_capacity(self.outputs.len());
        let mut change: HashMap<[u8; 32], u64> = HashMap::with_capacity(self.outputs.len());
        let mut funding: HashMap<[u8; 32], u64> = HashMap::with_capacity(self.outputs.len());
        for o in &self.outputs {
            let funded_by = o.output.transaction();
            by_image.insert(o.key_image, (o.amount, funded_by));
            *change.entry(funded_by).or_default() += o.amount;
            let seen = funding.entry(funded_by).or_insert(o.seen_height);
            *seen = (*seen).min(o.seen_height);
        }
        let mut changed = 0;
        for (height, spends) in blocks {
            for entry in self
                .history
                .iter_mut()
                .filter(|h| h.kind == EntryKind::Out && h.height == *height)
            {
                let old_hash = entry.tx_hash;
                if !funding
                    .get(&old_hash)
                    .is_some_and(|seen| *seen < entry.height)
                {
                    continue;
                }
                let Some(tx) = spends.iter().find(|tx| {
                    tx.images
                        .iter()
                        .any(|img| by_image.get(img).is_some_and(|(_, by)| *by == old_hash))
                }) else {
                    continue;
                };
                let spent: u64 = tx
                    .images
                    .iter()
                    .filter_map(|img| by_image.get(img).map(|(amount, _)| *amount))
                    .fold(0u64, u64::saturating_add);
                let back = change.get(&tx.hash).copied().unwrap_or(0);
                let amount = spent.saturating_sub(back).saturating_sub(tx.fee);
                entry.tx_hash = tx.hash;
                entry.amount = amount;
                entry.fee = Some(tx.fee);
                entry.label = "spent".to_string();
                changed += 1;
            }
        }
        changed + self.dedupe_outgoing()
    }

    /// One transaction is one payment: old per-input rows for the same
    /// spend collapse to one now that they carry the same hash.
    fn dedupe_outgoing(&mut self) -> usize {
        let before = self.history.len();
        let mut seen = HashSet::new();
        self.history
            .retain(|h| h.kind != EntryKind::Out || h.height == 0 || seen.insert(h.tx_hash));
        before - self.history.len()
    }
}

/// Outgoing rows repaired per pass. Each one needs its block, so this is
/// smaller than the fee batch; a handful of old rows is the common case.
pub const OUTGOING_REPAIR_MAX: usize = 8;

/// Fetch the transactions of one block, with the key images they spend.
pub async fn fetch_block_spends(daemon: &Daemon, height: u64) -> Result<Vec<BlockSpend>, String> {
    let bulk = AtomicBool::new(false);
    let mut blocks = fetch_chunk(daemon, height, height, &bulk).await?;
    let block = blocks
        .pop()
        .ok_or_else(|| format!("block {height}: empty response"))?;
    let mut spends = Vec::with_capacity(block.transactions.len());
    for (hash, tx) in block
        .block
        .transactions
        .iter()
        .copied()
        .zip(block.transactions.iter())
    {
        let fee = match tx {
            Transaction::V2 {
                proofs: Some(proofs),
                ..
            } => proofs.base.fee,
            _ => 0,
        };
        let mut images = Vec::new();
        for input in tx.prefix().inputs.iter() {
            if let Input::ToKey { key_image, .. } = input {
                images.push(key_image.to_bytes());
            }
        }
        spends.push(BlockSpend { hash, fee, images });
    }
    Ok(spends)
}

/// Rewrite outgoing rows that an old build named after their funding
/// transaction. Best-effort, a few blocks per pass.
pub async fn repair_outgoing_history(
    daemon: &Daemon,
    wallet: &mut OpenWallet,
    max: usize,
) -> Result<usize, String> {
    let heights = wallet.outgoing_repair_heights(max);
    if heights.is_empty() {
        return Ok(0);
    }
    let mut blocks = Vec::with_capacity(heights.len());
    for height in heights {
        match fetch_block_spends(daemon, height).await {
            Ok(spends) => blocks.push((height, spends)),
            // Keep what was fetched: a node that fails one block must not
            // discard the repairs already in hand.
            Err(e) => {
                if blocks.is_empty() {
                    return Err(e);
                }
                break;
            }
        }
    }
    Ok(wallet.apply_outgoing_repairs(&blocks))
}

/// A send recorded at broadcast but not yet seen in a block.
#[derive(Clone, Debug)]
pub struct PendingOutgoing {
    pub hash: [u8; 32],
    /// When it was broadcast, in Unix seconds. Zero for rows written before
    /// broadcast times were kept.
    pub time: u64,
    /// The signed transaction, so its inputs can be named without asking a
    /// node for a transaction it has already forgotten.
    pub hex: Option<String>,
}

/// What reconciliation decided about one pending row.
#[derive(Clone, Debug)]
pub enum PendingOutcome {
    /// The chain has it after all; fill in the block and let the scan date it.
    Mined(u64),
    /// It is not in the chain or the pool and never will be. Inputs still
    /// unspent on chain go back to the wallet.
    Dropped { unlock: Vec<[u8; 32]> },
}

/// How long an unmined transaction gets to reappear before it is treated as
/// dropped. A transaction can sit in a peer's pool out of sight, and a fee
/// too low for the current block can still be mined later.
const PENDING_GRACE: u64 = 24 * 60 * 60;

/// Rows written before broadcast times were kept are given the benefit of
/// the doubt in the same way an old transaction is: they are old enough.
fn pending_is_ripe(time: u64, now: u64) -> bool {
    time == 0 || now.saturating_sub(time) >= PENDING_GRACE
}

/// The inputs a ripe send may give back, when it may be called dropped.
///
/// Only a send whose inputs are all *still unspent* can be deleted: nobody
/// took the coins, so no payment happened. If even one input is spent — in
/// a block or in a pool — the money did leave, whatever hash the row
/// carries, and removing the row would erase a real payment from the
/// history. Such a row is kept and left for the scan, a `/rescan`, or the
/// funding-hash repair to name the transaction that spent the coins.
fn dropped_images(images: &[[u8; 32]], status: &[u64]) -> Option<Vec<[u8; 32]>> {
    if status.iter().any(|s| *s != 0) {
        return None;
    }
    Some(images.to_vec())
}

impl OpenWallet {
    /// Outgoing rows still waiting for a block, with the signed bytes that
    /// say which inputs they would spend.
    pub fn pending_outgoing(&self) -> Vec<PendingOutgoing> {
        self.history
            .iter()
            .filter(|h| h.kind == EntryKind::Out && h.height == 0)
            .map(|h| PendingOutgoing {
                hash: h.tx_hash,
                time: h.time,
                hex: h.hex.clone(),
            })
            .collect()
    }

    /// Apply reconstructed outcomes. Returns how many rows or outputs
    /// changed, so a caller knows whether to save.
    pub fn settle_pending(&mut self, outcomes: &[([u8; 32], PendingOutcome)]) -> usize {
        let mut changed = 0;
        for (hash, outcome) in outcomes {
            match outcome {
                PendingOutcome::Mined(height) => {
                    for entry in self
                        .history
                        .iter_mut()
                        .filter(|h| h.kind == EntryKind::Out && h.height == 0 && h.tx_hash == *hash)
                    {
                        entry.height = *height;
                        // Back to "time unknown", so the block-time repair
                        // dates it with the block rather than the broadcast.
                        entry.time = 0;
                        changed += 1;
                    }
                }
                PendingOutcome::Dropped { unlock } => {
                    let before = self.history.len();
                    self.history.retain(|h| {
                        !(h.kind == EntryKind::Out && h.height == 0 && h.tx_hash == *hash)
                    });
                    changed += before - self.history.len();
                    for image in unlock {
                        if let Some(&idx) = self.key_images.get(image) {
                            if self.outputs[idx].spent {
                                self.outputs[idx].spent = false;
                                changed += 1;
                            }
                        }
                    }
                }
            }
        }
        changed
    }
}

/// Parse the key images a signed transaction spends from its stored hex.
fn tx_key_images(hex_str: &str) -> Result<Vec<[u8; 32]>, String> {
    let bytes = hex::decode(hex_str.trim()).map_err(|e| format!("pending tx hex: {e}"))?;
    let tx: Transaction =
        Transaction::read(&mut bytes.as_slice()).map_err(|e| format!("pending tx bytes: {e}"))?;
    let mut images = Vec::new();
    for input in tx.prefix().inputs.iter() {
        if let Input::ToKey { key_image, .. } = input {
            images.push(key_image.to_bytes());
        }
    }
    Ok(images)
}

/// Hashes a node currently holds in its transaction pool.
async fn pool_hashes(daemon_url: &str) -> Result<HashSet<[u8; 32]>, String> {
    let ep = crate::node_auth::endpoint(daemon_url).await?;
    let res = ep
        .post_json("get_transaction_pool_hashes", &serde_json::json!({}))
        .await
        .map_err(|e| format!("transaction pool: {e}"))?;
    if let Some(e) = res.get("error") {
        return Err(format!("transaction pool: {e}"));
    }
    if res.get("untrusted").and_then(|v| v.as_bool()) == Some(true) {
        return Err("transaction pool: node is in bootstrap mode".to_string());
    }
    let hashes = res
        .get("tx_hashes")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "transaction pool: no hashes".to_string())?;
    Ok(hashes
        .iter()
        .filter_map(|h| h.as_str())
        .filter_map(|h| hex::decode(h).ok())
        .filter_map(|b| <[u8; 32]>::try_from(b.as_slice()).ok())
        .collect())
}

/// 0 = unspent, 1 = spent in a block, 2 = spent in the pool, for each
/// key image, in order.
async fn key_image_status(daemon_url: &str, images: &[[u8; 32]]) -> Result<Vec<u64>, String> {
    let body = serde_json::json!({
        "key_images": images.iter().map(hex::encode).collect::<Vec<_>>(),
    });
    let ep = crate::node_auth::endpoint(daemon_url).await?;
    let res = ep
        .post_json("is_key_image_spent", &body)
        .await
        .map_err(|e| format!("key images: {e}"))?;
    if let Some(e) = res.get("error") {
        return Err(format!("key images: {e}"));
    }
    let status = res
        .get("spent_status")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "key images: no status".to_string())?;
    let status: Vec<u64> = status.iter().filter_map(|v| v.as_u64()).collect();
    if status.len() != images.len() {
        return Err("key images: status length mismatch".to_string());
    }
    Ok(status)
}

/// Decide what happened to pending sends. Network first, no wallet lock
/// needed; the caller applies the answers with [`OpenWallet::settle_pending`].
pub async fn check_pending_outgoing(
    daemon_url: &str,
    pending: &[PendingOutgoing],
) -> Result<Vec<([u8; 32], PendingOutcome)>, String> {
    if pending.is_empty() {
        return Ok(vec![]);
    }
    let pool = pool_hashes(daemon_url).await?;
    let now = now_unix();
    let mut outcomes = Vec::new();
    for tx in pending {
        if pool.contains(&tx.hash) {
            continue;
        }
        match transaction_chain_height(daemon_url, &hex::encode(tx.hash)).await {
            Ok(Some(height)) => {
                outcomes.push((tx.hash, PendingOutcome::Mined(height)));
                continue;
            }
            // A node that could not answer must not make a transaction
            // look dropped. Ask again on the next pass.
            Err(_) => continue,
            Ok(None) => {}
        }
        if !pending_is_ripe(tx.time, now) {
            continue;
        }
        let Some(hex) = &tx.hex else {
            continue;
        };
        let Ok(images) = tx_key_images(hex) else {
            continue;
        };
        let Ok(status) = key_image_status(daemon_url, &images).await else {
            continue;
        };
        // A spent input means the money left, and a copy in the pool means
        // the story is not over: either way the row and its inputs stay.
        let Some(unlock) = dropped_images(&images, &status) else {
            continue;
        };
        outcomes.push((tx.hash, PendingOutcome::Dropped { unlock }));
    }
    Ok(outcomes)
}

/// Fill in block times for history recorded before times were kept.
///
/// One block fetch per distinct height, `max` per call so a long history
/// trickles in as the scan runs instead of stalling it. Returns how many
/// entries were dated.
pub async fn backfill_times(
    daemon: &Daemon,
    wallet: &mut OpenWallet,
    max: usize,
) -> Result<usize, String> {
    let heights = wallet.heights_needing_time(max);
    if heights.is_empty() {
        return Ok(0);
    }
    let mut times = Vec::with_capacity(heights.len());
    for height in heights {
        // A full block is heavier than a header, but a block is the only
        // thing the interface serves, and each height is fetched once in
        // the life of the file.
        // Fully qualified: the unvalidated interface has a method of the
        // same name, and the validated one is the one worth trusting.
        let block = ProvidesBlockchain::block_by_number(daemon, height as usize)
            .await
            .map_err(|e| format!("block {height}: {e}"))?;
        times.push((height, block.header.timestamp));
    }
    Ok(wallet.apply_times(&times))
}

// --- scanning -----------------------------------------------------------

/// A batch's blocks, fetched but not yet applied.
///
/// Fetching is where a batch spends its time and it needs nothing from
/// the wallet, so the halves are separate: a caller may drop the wallet
/// lock across [`fetch_batch`] and take it only for [`apply_batch`].
/// Holding that lock over the network froze the progress percentage on
/// screen and made a quit wait for a whole batch.
pub struct FetchedBatch {
    /// One past the last block in `blocks`, capped at the tip.
    pub to: u64,
    pub blocks: Vec<ScannableBlock>,
}

/// A few independent connections to one daemon used to fetch blocks.
///
/// `SimpleRequestTransport` reads each response before it will send the
/// next request, so one connection serialises a sync no matter how much
/// work is queued. Several connections let a batch overlap the two
/// round trips (block, then its transactions) a block costs.
pub struct FetchLanes {
    lanes: Vec<Daemon>,
    /// Set false when this node rejects `get_blocks.bin`. Later batches
    /// then use per-block JSON across the lanes instead of waiting out
    /// the bulk timeout on every chunk. A new `connect` tries bulk again,
    /// so switching nodes is not stuck on the previous node's answer.
    /// `rebuild` keeps the flag: replacing dead sockets must not turn a
    /// refused bulk download back on.
    bulk: Arc<AtomicBool>,
}

/// One lane's request budget.
///
/// Above [`BULK_WAIT`] on purpose: a chunk that is served slowly must run
/// out of *our* patience, not the socket's, or the transport aborts a
/// download that was only a few seconds from finishing — which the node
/// records as a client that closed the channel mid-response. Per-block
/// requests are small and still fail in seconds when the node is gone.
const LANE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

async fn open_lane(url: &str) -> Result<Daemon, String> {
    // `connect_with_timeout` dials the original address itself, so an
    // `.onion` lane still finds the login filed under its onion host.
    crate::session::Session::connect_with_timeout(url, LANE_TIMEOUT)
        .await
        .map_err(|e| format!("lane: {e}"))
}

impl FetchLanes {
    /// Open `extra + 1` fetch connections to `url`, and keep `daemon` only
    /// if none open — the handle passed in carries the calling code's
    /// timeout, which is shorter than a bulk chunk is allowed to take.
    /// A lane that fails to open is skipped: fewer lanes is slower, not
    /// broken.
    pub async fn connect(url: &str, daemon: Daemon, extra: usize) -> Self {
        let mut lanes = Vec::with_capacity(extra + 1);
        for _ in 0..=extra {
            match open_lane(url).await {
                Ok(lane) => lanes.push(lane),
                Err(_) if lanes.is_empty() => lanes.push(daemon.clone()),
                Err(_) => break,
            }
        }
        Self {
            lanes,
            bulk: Arc::new(AtomicBool::new(true)),
        }
    }

    pub fn primary(&self) -> &Daemon {
        &self.lanes[0]
    }

    /// Replace the lane set after a failed fetch.
    ///
    /// A lane that has gone away (node restart, idle timeout, a rate
    /// limit) fails every batch it is handed, so retrying the same
    /// connections turns one bad lane into a permanently stuck sync.
    /// Fresh transports are opened against `url`; if even the primary
    /// refuses, the old handle is kept so the retry still has somewhere
    /// to go rather than leaving a sync with no lanes at all.
    pub fn uses_bulk(&self) -> bool {
        self.bulk.load(Ordering::Relaxed)
    }

    /// The node refused or hung the bulk download. Later batches stay on
    /// per-block JSON until a new `connect`.
    pub fn abandon_bulk(&self) {
        self.bulk.store(false, Ordering::Relaxed);
    }

    pub async fn rebuild(&mut self, url: &str, extra: usize) {
        let keep_bulk = self.uses_bulk();
        let fallback = self.lanes[0].clone();
        *self = Self::connect(url, fallback, extra).await;
        if !keep_bulk {
            self.abandon_bulk();
        }
    }

    /// Round-robin over chunks, not heights: a chunk is one ranged
    /// request, and no two in-flight chunks may share a connection.
    fn for_chunk(&self, chunk: usize) -> Daemon {
        self.lanes[chunk % self.lanes.len()].clone()
    }

    pub fn count(&self) -> usize {
        self.lanes.len()
    }
}

/// Fetch the contiguous blocks `plan` asks for, capped at `tip`.
///
/// Blocks are fetched a chunk at a time across the lanes and returned in
/// height order, so the wallet stays a faithful replay of the chain. The
/// daemon still sees one request at a time per connection.
///
/// Holds no wallet state: nothing here reads or writes the wallet, which
/// is what lets a caller drop its lock across the network.
pub async fn fetch_batch(
    lanes: &FetchLanes,
    plan: ScanPlan,
    tip: u64,
) -> Result<FetchedBatch, String> {
    let from = plan.from;
    let end = from.saturating_add(plan.count).min(tip.saturating_add(1));
    if from >= end {
        return Ok(FetchedBatch {
            to: end,
            blocks: Vec::new(),
        });
    }

    // A node that answers `get_blocks.bin` gets one large request: slicing
    // it into lane-sized crumbs throws the bulk response away. A node that
    // rejects it has `bulk` cleared, and the batch is split across the
    // lanes the way the per-block path needs.
    let window = lanes.count().max(1);
    let span = end - from;
    let chunk = if lanes.bulk.load(Ordering::Relaxed) {
        FETCH_CHUNK.min(span).max(1)
    } else {
        FETCH_CHUNK.min(span.div_ceil(window as u64)).max(1)
    };
    let mut chunks: Vec<(u64, u64)> = Vec::new();
    let mut lo = from;
    while lo < end {
        let hi = (lo + chunk - 1).min(end - 1);
        chunks.push((lo, hi));
        lo = hi + 1;
    }
    let mut tasks = JoinSet::new();
    let mut ready: BTreeMap<u64, Vec<ScannableBlock>> = BTreeMap::new();
    let mut next_chunk = 0usize;
    let mut next_block = from;
    let mut blocks = Vec::with_capacity((end - from) as usize);

    while next_block < end {
        while next_chunk < chunks.len() && tasks.len() < window {
            let (lo, hi) = chunks[next_chunk];
            let daemon = lanes.for_chunk(next_chunk);
            let bulk = Arc::clone(&lanes.bulk);
            tasks.spawn(async move {
                fetch_chunk(&daemon, lo, hi, &bulk)
                    .await
                    .map(|found| (lo, found))
                    .map_err(|e| (lo, e))
            });
            next_chunk += 1;
        }
        if let Some(mut got) = ready.remove(&next_block) {
            next_block += got.len() as u64;
            blocks.append(&mut got);
            continue;
        }
        match tasks.join_next().await {
            Some(Ok(Ok((lo, found)))) => {
                if found.is_empty() {
                    return Err(format!("chunk {lo}: no blocks returned"));
                }
                ready.insert(lo, found);
            }
            Some(Ok(Err((lo, e)))) => return Err(format!("chunk {lo}: {e}")),
            Some(Err(e)) => return Err(format!("chunk fetch: {e}")),
            None => return Err("chunk fetch stopped early".to_string()),
        }
    }

    Ok(FetchedBatch { to: end, blocks })
}

/// Apply a fetched batch in height order and move the cursors.
///
/// This is the CPU half: scanning a block is where the wallet lock must
/// be held, and it is short compared with the fetch that produced it.
pub fn apply_batch(
    wallet: &mut OpenWallet,
    plan: ScanPlan,
    fetched: FetchedBatch,
    tip: u64,
) -> Result<SyncStep, String> {
    // The cursor moved between planning this batch and taking the lock
    // for it: `/rescan` runs between batches, and a widened range rewinds
    // from inside one. These blocks are contiguous with the cursor the
    // plan was made from, not with the current one, so applying them
    // would skip a range of the chain.
    if plan.epoch != wallet.epoch {
        return Ok(SyncStep {
            phase: plan.phase,
            from: plan.from,
            to: plan.from,
            new_outputs: 0,
            new_amount: 0,
            complete: false,
            widened: false,
            stale: true,
        });
    }

    let was_partial = wallet.is_partial();
    let FetchedBatch { to, blocks } = fetched;
    if !blocks.is_empty() {
        // Deferred registration: the keys the coverage promises are
        // derived here, once per process, not on every open — and only
        // when there is actually a block to read with them.
        wallet.prepare_scan();
    }
    let mut new_outputs = 0usize;
    let mut new_amount = 0u64;
    for (i, block) in blocks.into_iter().enumerate() {
        let (count, amount) = scan_block(wallet, block, plan.from + i as u64)?;
        new_outputs += count;
        new_amount += amount;
    }

    // A payment on the edge of the scanned range means this wallet is
    // handing out more subaddresses than it scans for. Widen, and read
    // the chain again from the start: the blocks just scanned were read
    // without the keys for the wider range.
    let widened = wallet.widen_subaddresses();

    if widened {
        wallet.scanned = wallet.restore_height;
        wallet.fast = None;
    } else {
        let (fast, scanned) = apply_scan(plan.fast, wallet.scanned, plan.phase, to);
        wallet.fast = fast;
        wallet.scanned = scanned;
    }

    // Keep the restore index current, but only when the scan is whole:
    // mid-backfill the earliest receive *seen* is not the earliest there
    // is, and recording it would send a future restore past old funds.
    // The transition out of partial counts too: the newest outputs may
    // have all arrived in the recent pass, which could not record them.
    if !widened && !wallet.is_partial() && (new_outputs > 0 || was_partial) {
        if let Some(first) = wallet.outputs.iter().map(|o| o.seen_height).min() {
            remember_restore_height(&wallet.address(), first);
        }
    }

    Ok(SyncStep {
        phase: plan.phase,
        from: plan.from,
        to,
        new_outputs,
        new_amount,
        complete: !widened && !wallet.is_partial() && wallet.scanned > tip,
        widened,
        stale: false,
    })
}

/// The next batch to fetch, decided from the wallet's cursors alone.
pub fn next_batch(wallet: &OpenWallet, tip: u64, batch: u64) -> ScanPlan {
    ScanPlan {
        epoch: wallet.epoch,
        ..scan_plan(
            wallet.restore_height,
            wallet.scanned,
            wallet.fast,
            tip,
            batch,
        )
    }
}

/// Where the next batch comes from, given the wallet's two cursors.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ScanPlan {
    pub phase: ScanPhase,
    pub from: u64,
    pub count: u64,
    /// The near-tip region *before* scanning: a pass may open here.
    pub fast: Option<FastScan>,
    /// The wallet epoch this plan was made under; `next_batch` stamps it
    /// and `apply_batch` refuses a plan stamped with an older one.
    pub epoch: u64,
}

/// Decide the next batch. Pure, so the ordering rules can be tested
/// without a chain.
///
/// The near-tip pass goes first because its whole purpose is a fast
/// answer; afterwards it costs only the few blocks mined since the last
/// step to keep it current, and the backfill gets the rest of the time.
pub fn scan_plan(
    restore_height: u64,
    scanned: u64,
    fast: Option<FastScan>,
    tip: u64,
    batch: u64,
) -> ScanPlan {
    let batch = batch.max(1);
    let top = tip.saturating_add(1);
    // A restore from genesis (or any height more than a window back) opens
    // the near-tip pass once; a wallet younger than the window has no gap
    // to skip and scans straight through. A cursor already inside the
    // window has nothing to skip either — never rescan backwards for it.
    let fast = fast.or_else(|| {
        let lo = tip.saturating_sub(FAST_WINDOW);
        (restore_height < lo && scanned < lo).then_some(FastScan { lo, done: lo })
    });
    match fast {
        Some(f) if f.done < top => ScanPlan {
            phase: ScanPhase::Recent,
            from: f.done,
            count: (top - f.done).min(batch),
            fast: Some(f),
            epoch: 0,
        },
        Some(f) if scanned < f.lo => ScanPlan {
            phase: ScanPhase::Backfill,
            from: scanned,
            count: (f.lo - scanned).min(batch),
            fast: Some(f),
            epoch: 0,
        },
        // Both regions are done: join them and carry on as one cursor.
        Some(f) => ScanPlan {
            phase: ScanPhase::Backfill,
            from: f.lo,
            count: 0,
            fast: Some(f),
            epoch: 0,
        },
        None => ScanPlan {
            phase: ScanPhase::Plain,
            from: scanned,
            count: top.saturating_sub(scanned).min(batch),
            fast: None,
            epoch: 0,
        },
    }
}

/// Apply a finished batch to the cursors: move the one that owns the
/// scanned region, and join the two when the backfill reaches the window.
/// `to` is where the scan actually stopped, not where it was asked to.
pub fn apply_scan(
    fast: Option<FastScan>,
    scanned: u64,
    phase: ScanPhase,
    to: u64,
) -> (Option<FastScan>, u64) {
    match (phase, fast) {
        (ScanPhase::Recent, Some(f)) => (
            Some(FastScan {
                lo: f.lo,
                done: f.done.max(to),
            }),
            scanned,
        ),
        (ScanPhase::Backfill, Some(f)) if to >= f.lo => (None, f.done.max(scanned)),
        (ScanPhase::Backfill, fast) => (fast, scanned.max(to)),
        (ScanPhase::Plain, _) | (ScanPhase::Recent, None) => (None, scanned.max(to)),
    }
}

/// One step of a two-phase sync. `complete` means every block at or
/// below `tip` has been scanned and no gap is left, so the balance is
/// final rather than provisional.
pub struct SyncStep {
    pub phase: ScanPhase,
    pub from: u64,
    pub to: u64,
    pub new_outputs: usize,
    /// What those outputs are worth. A UI with a screen in front of
    /// someone uses it to say "you were paid X", which a count cannot.
    pub new_amount: u64,
    pub complete: bool,
    /// The subaddress range was widened, so the scan restarted from
    /// `restore_height`. The batch's own progress did not count.
    pub widened: bool,
    /// The batch was fetched for a cursor that has since moved (a
    /// `/rescan`, a widened range). Nothing was applied; ask again.
    pub stale: bool,
}

/// Scan one batch in whichever region comes next, then advance the
/// cursors. The single entry point for every syncing caller (TUI,
/// headless session, agent) so they cannot disagree about the order.
pub async fn sync_once(
    lanes: &FetchLanes,
    wallet: &mut OpenWallet,
    tip: u64,
    batch: u64,
) -> Result<SyncStep, String> {
    let plan = next_batch(wallet, tip, batch);
    let fetched = fetch_batch(lanes, plan, tip).await?;
    apply_batch(wallet, plan, fetched, tip)
}

/// A node that resets or times out `get_blocks.bin` is still a usable
/// daemon. Those failures mean "this download shape is refused", not
/// "the chain is unreachable". A hash mismatch is the opposite: the node
/// answered, and the answer did not match the block.
/// How long a bulk download may sit with no answer before the scan gives
/// up on that shape and uses per-block JSON.
///
/// 60s is the floor on what the bulk path has to beat: 250 blocks slower
/// than that is under 4 blocks/s, worse than the per-block fallback, so
/// waiting longer only delays the switch. The earlier 20s aborted a local
/// node that was merely busy — every chunk ended in a closed connection,
/// visible in the node's log as `Interface error (Hyper(ChannelClosed))`.
const BULK_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// True when `err` means the node will not serve `get_blocks.bin`, so
/// the scan should switch paths instead of waiting and retrying it.
pub fn bulk_gave_up(err: &str) -> bool {
    bulk_rejected(err)
}

fn bulk_rejected(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    !e.contains("is not")
        && (e.contains("reset")
            || e.contains("timeout")
            || e.contains("timed out")
            || e.contains("closed")
            || e.contains("connection")
            || e.contains("eof")
            || e.contains("refused")
            || e.contains("incomplete")
            || e.contains("prunable"))
}

/// Fetch blocks `[from, to]` as scannable blocks.
///
/// Tries `get_blocks.bin` first. Any curated remote node is valid; one
/// that rejects the bulk download is remembered on `bulk` and scanned
/// with per-block JSON instead. Switching nodes builds a fresh
/// [`FetchLanes`], which tries the bulk download again.
async fn fetch_chunk(
    daemon: &Daemon,
    from: u64,
    to: u64,
    bulk: &AtomicBool,
) -> Result<Vec<ScannableBlock>, String> {
    if bulk.load(Ordering::Relaxed) {
        // Drop the bulk attempt on the timeout. The caller rebuilds the
        // lanes, so the half-read connection is not reused for the
        // per-block fallback — one transport will not send the next
        // request until this response is finished.
        match tokio::time::timeout(BULK_WAIT, fetch_chunk_bin(daemon, from, to)).await {
            Ok(Ok(blocks)) => return Ok(blocks),
            Ok(Err(e)) if bulk_rejected(&e) => {
                bulk.store(false, Ordering::Relaxed);
                return Err(e);
            }
            Ok(Err(e)) => return Err(e),
            Err(_) => {
                bulk.store(false, Ordering::Relaxed);
                return Err("bulk download timed out".to_string());
            }
        }
    }
    fetch_chunk_json(daemon, from, to).await
}

/// One `get_blocks.bin` response for `[from, to]`.
///
/// The library already falls back to JSON when the node sends an all-zero
/// `prunable_hash`. A reset or a timeout surfaces as an error, which
/// [`fetch_chunk`] turns into the explicit JSON path.
async fn fetch_chunk_bin(
    daemon: &Daemon,
    from: u64,
    to: u64,
) -> Result<Vec<ScannableBlock>, String> {
    let want = to - from + 1;
    let raw = ProvidesUnvalidatedScannableBlocks::contiguous_scannable_blocks(
        daemon,
        from as usize..=to as usize,
    )
    .await
    .map_err(|e| format!("blocks {from}-{to}: {e}"))?;
    if raw.len() as u64 != want {
        return Err(format!(
            "blocks {from}-{to}: got {} instead of {want}",
            raw.len()
        ));
    }

    let mut out = Vec::with_capacity(raw.len());
    for (offset, got) in raw.into_iter().enumerate() {
        let height = from + offset as u64;
        if got.block.number() != height as usize {
            return Err(format!(
                "block {height}: daemon returned {}",
                got.block.number()
            ));
        }
        if got.transactions.len() != got.block.transactions.len() {
            return Err(format!(
                "block {height}: {} transactions for {} hashes",
                got.transactions.len(),
                got.block.transactions.len()
            ));
        }
        let mut transactions = Vec::with_capacity(got.transactions.len());
        for (hash, tx) in got.block.transactions.iter().copied().zip(got.transactions) {
            let tx = tx.verify_as_possible(hash).map_err(|actual| {
                format!(
                    "block {height}: transaction {} is not {} at its position",
                    hex::encode(actual),
                    hex::encode(hash)
                )
            })?;
            transactions.push(tx);
        }
        let first_index = match got.output_index_for_first_ringct_output {
            Some(index) => Some(index),
            None => anchor_index(daemon, &got.block, &transactions).await?,
        };
        out.push(ScannableBlock {
            block: got.block,
            transactions,
            output_index_for_first_ringct_output: first_index,
        });
    }
    Ok(out)
}

/// Per-block JSON fetch for a node that will not serve `get_blocks.bin`.
///
/// One request per block for the header, transactions batched, and a
/// single output-index anchor for the chunk. Slower than the bulk path,
/// and the way every remote node still scans.
async fn fetch_chunk_json(
    daemon: &Daemon,
    from: u64,
    to: u64,
) -> Result<Vec<ScannableBlock>, String> {
    const TX_BATCH: usize = 256;
    let want = to - from + 1;
    let blocks =
        ProvidesUnvalidatedBlockchain::contiguous_blocks(daemon, from as usize..=to as usize)
            .await
            .map_err(|e| format!("blocks {from}-{to}: {e}"))?;
    if blocks.len() as u64 != want {
        return Err(format!(
            "blocks {from}-{to}: got {} instead of {want}",
            blocks.len()
        ));
    }

    let hashes: Vec<[u8; 32]> = blocks
        .iter()
        .flat_map(|block| block.transactions.iter().copied())
        .collect();
    let mut fetched = Vec::with_capacity(hashes.len());
    for window in hashes.chunks(TX_BATCH) {
        let mut got = ProvidesUnvalidatedTransactions::pruned_transactions(daemon, window)
            .await
            .map_err(|e| format!("transactions {from}-{to}: {e}"))?;
        fetched.append(&mut got);
    }
    let mut next_tx = fetched.into_iter();

    let mut next_index: Option<u64> = None;
    let mut out = Vec::with_capacity(blocks.len());
    for block in blocks {
        let mut first_index = None;
        let miner = block.miner_transaction();
        advance_index(
            daemon,
            &mut next_index,
            &mut first_index,
            miner.hash(),
            matches!(miner, Transaction::V1 { .. }),
            miner.prefix().outputs.len(),
        )
        .await?;

        let mut transactions = Vec::with_capacity(block.transactions.len());
        for hash in block.transactions.clone() {
            let Some(tx) = next_tx.next() else {
                return Err(format!("block {}: transactions ran out", block.number()));
            };
            let is_v1 = matches!(tx.as_ref(), Transaction::V1 { .. });
            let outputs = tx.as_ref().prefix().outputs.len();
            let tx = tx.verify_as_possible(hash).map_err(|actual| {
                format!(
                    "block {}: transaction {} is not {} at its position",
                    block.number(),
                    hex::encode(actual),
                    hex::encode(hash)
                )
            })?;
            advance_index(
                daemon,
                &mut next_index,
                &mut first_index,
                hash,
                is_v1,
                outputs,
            )
            .await?;
            transactions.push(tx);
        }
        out.push(ScannableBlock {
            block,
            transactions,
            output_index_for_first_ringct_output: first_index,
        });
    }
    Ok(out)
}

/// The RingCT output index for a block the bulk fetch did not anchor.
///
/// One `get_o_indexes` for the first RingCT transaction, then the output
/// counts. Used only when `get_blocks.bin` omitted the index.
async fn anchor_index(
    daemon: &Daemon,
    block: &monero_oxide::block::Block,
    transactions: &[Transaction<monero_oxide::transaction::Pruned>],
) -> Result<Option<u64>, String> {
    let mut next = None;
    let mut first = None;
    let miner = block.miner_transaction();
    advance_index(
        daemon,
        &mut next,
        &mut first,
        miner.hash(),
        matches!(miner, Transaction::V1 { .. }),
        miner.prefix().outputs.len(),
    )
    .await?;
    for (hash, tx) in block.transactions.iter().copied().zip(transactions) {
        if first.is_some() {
            break;
        }
        advance_index(
            daemon,
            &mut next,
            &mut first,
            hash,
            matches!(tx, Transaction::V1 { .. }),
            tx.prefix().outputs.len(),
        )
        .await?;
    }
    Ok(first)
}

/// Advance the running RingCT output index past one transaction, asking
/// the daemon for the absolute index the first time it is needed and
/// deriving every later one from the output counts.
async fn advance_index(
    daemon: &Daemon,
    next: &mut Option<u64>,
    first: &mut Option<u64>,
    hash: [u8; 32],
    is_v1: bool,
    outputs: usize,
) -> Result<(), String> {
    if is_v1 {
        return Ok(());
    }
    if next.is_none() && outputs > 0 {
        let indexes = ProvidesUnvalidatedOutputs::output_indexes(daemon, hash)
            .await
            .map_err(|e| format!("output indexes {}: {e}", hex::encode(hash)))?;
        if indexes.len() != outputs {
            return Err(format!(
                "transaction {} has {outputs} outputs but the daemon returned {}",
                hex::encode(hash),
                indexes.len()
            ));
        }
        *next = Some(indexes[0]);
    }
    *first = first.or(*next);
    if let Some(n) = next {
        let outputs = u64::try_from(outputs).map_err(|_| "too many outputs".to_string())?;
        *n = n
            .checked_add(outputs)
            .ok_or_else(|| "output index overflowed u64".to_string())?;
    }
    Ok(())
}

/// Apply one fetched block: detect spends, scan for our outputs, ingest.
fn scan_block(
    wallet: &mut OpenWallet,
    block: ScannableBlock,
    height: u64,
) -> Result<(usize, u64), String> {
    // Everything the scan must not lose is read in one pass before
    // `scan` takes ownership of the block; the fee is part of the
    // transaction, not of the payment, so a scanned spend has to
    // report it the way a send recorded at broadcast does.
    let time = block.block.header.timestamp; // only the header carries one
    let mut images_by_tx: Vec<Vec<[u8; 32]>> = Vec::with_capacity(block.transactions.len());
    let mut fees: Vec<u64> = Vec::with_capacity(block.transactions.len());
    for tx in &block.transactions {
        // Key images per transaction, so a spend is recorded against the
        // transaction that spent the coins, not the one that funded them.
        // Miner transactions only create coins, so only the others spend.
        let mut images = Vec::new();
        for input in tx.prefix().inputs.iter() {
            if let Input::ToKey { key_image, .. } = input {
                images.push(key_image.to_bytes());
            }
        }
        images_by_tx.push(images);
        fees.push(match tx {
            Transaction::V2 {
                proofs: Some(proofs),
                ..
            } => proofs.base.fee,
            // A v1 transaction predates RingCT and carries no fee field;
            // it also cannot spend this wallet's CLSAG outputs.
            _ => 0,
        });
    }
    // The hashes come from the block itself, which is the only place they
    // are stated; the transactions are aligned with them by position.
    // This is a clone, not a move: `Scanner::scan` refuses a block whose
    // hash list was emptied, because its count must match the
    // transactions (`scan.rs`: "more/less transactions than it should
    // have"); a coinbase-only block is the only one that survived a move.
    let hashes: Vec<[u8; 32]> = block.block.transactions.clone();
    // Scanning first lets a spend be netted against its own change: our
    // outputs of the same transaction are what came back, not what left.
    let found: Vec<(WalletOutput, u64)> = wallet
        .scanner
        .scan(block)
        .map_err(|e| format!("scan {height}: {e}"))?
        .ignore_additional_timelock()
        .into_iter()
        .map(|o| (o, height))
        .collect();
    let mut change: HashMap<[u8; 32], u64> = HashMap::with_capacity(found.len());
    for (output, _) in &found {
        *change.entry(output.transaction()).or_default() += output.commitment().amount;
    }
    for (i, images) in images_by_tx.iter().enumerate() {
        let Some(tx_hash) = hashes.get(i) else { break };
        if !images.is_empty() {
            let back = change.get(tx_hash).copied().unwrap_or(0);
            let fee = fees.get(i).copied().unwrap_or(0);
            wallet.mark_spent_images(images, height, time, *tx_hash, back, fee);
        }
    }
    // A send recorded at broadcast is pending until its block shows up.
    wallet.confirm_pending(&hashes, height, time);
    let (received, count) = wallet.ingest(found, time);
    Ok((count, received))
}

// --- sending ------------------------------------------------------------

pub struct SendResult {
    pub tx_hash: [u8; 32],
    pub inputs_sum: u64,
    pub n_inputs: usize,
    /// The fee the signed transaction actually pays, not an estimate.
    pub fee: u64,
}

/// How urgent a transaction is, in the four levels a node quotes rates
/// for. The names are what `/fee` accepts; `Normal` is the default a
/// wallet uses when nobody says otherwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FeeLevel {
    Low,
    #[default]
    Normal,
    Elevated,
    Priority,
}

impl FeeLevel {
    pub const ALL: [FeeLevel; 4] = [
        FeeLevel::Low,
        FeeLevel::Normal,
        FeeLevel::Elevated,
        FeeLevel::Priority,
    ];

    pub fn name(self) -> &'static str {
        match self {
            FeeLevel::Low => "low",
            FeeLevel::Normal => "normal",
            FeeLevel::Elevated => "elevated",
            FeeLevel::Priority => "priority",
        }
    }

    /// Accept both the Monero node's words and the wallet's: `unimportant`
    /// is what the RPC calls `low`, and `high` is the obvious reading of
    /// `elevated`.
    pub fn from_name(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "low" | "unimportant" | "slow" => Some(FeeLevel::Low),
            "normal" | "default" | "medium" => Some(FeeLevel::Normal),
            "elevated" | "high" | "fast" => Some(FeeLevel::Elevated),
            "priority" | "urgent" => Some(FeeLevel::Priority),
            _ => None,
        }
    }

    /// The next level, wrapping.
    pub fn next(self) -> Self {
        match self {
            FeeLevel::Low => FeeLevel::Normal,
            FeeLevel::Normal => FeeLevel::Elevated,
            FeeLevel::Elevated => FeeLevel::Priority,
            FeeLevel::Priority => FeeLevel::Low,
        }
    }

    pub fn priority(self) -> FeePriority {
        match self {
            FeeLevel::Low => FeePriority::Unimportant,
            FeeLevel::Normal => FeePriority::Normal,
            FeeLevel::Elevated => FeePriority::Elevated,
            FeeLevel::Priority => FeePriority::Priority,
        }
    }
}

/// A built-but-unsigned transaction, quoted so the confirm screen can
/// show the fee it will really pay.
#[derive(Clone, Copy, Debug)]
pub struct FeeEstimate {
    pub fee: u64,
    pub change: u64,
    pub inputs_sum: u64,
    pub n_inputs: usize,
    /// Everything being paid, fee excluded. One recipient or ten, this
    /// is the number the person is actually sending.
    pub total: u64,
}

fn payment_total(payments: &[(MoneroAddress, u64)]) -> u64 {
    payments
        .iter()
        .fold(0u64, |sum, &(_, a)| sum.saturating_add(a))
}

/// The quote the review screen shows: what goes out, what comes back.
fn fee_estimate(fee: u64, total: u64, inputs_sum: u64, n_inputs: usize) -> FeeEstimate {
    FeeEstimate {
        fee,
        total,
        inputs_sum,
        n_inputs,
        change: inputs_sum.saturating_sub(total).saturating_sub(fee),
    }
}

/// What a batch has to satisfy before it is worth building. A zero
/// amount pays nothing and a repeated address is almost always a paste
/// mistake, so both are refused here rather than discovered by the
/// person receiving two payments of the same size.
fn check_payments(payments: &[(MoneroAddress, u64)]) -> Result<(), String> {
    if payments.is_empty() {
        return Err("no recipients".to_string());
    }
    if payments.iter().any(|&(_, a)| a == 0) {
        return Err("a recipient has no amount".to_string());
    }
    let mut seen: Vec<String> = Vec::with_capacity(payments.len());
    for (addr, _) in payments {
        // The canonical encoding, not the typed text: one address has
        // several spellings, and comparing what was typed would let the
        // same address through twice.
        let canon = addr.to_string();
        if seen.contains(&canon) {
            return Err("two rows pay the same address".to_string());
        }
        seen.push(canon);
    }
    Ok(())
}

/// A rolling day, in seconds, for the daily spend cap.
pub const SPEND_WINDOW_SECS: u64 = 86_400;

/// Owner-only escape hatch name. The MCP server refuses every send
/// unless at least one cap is set, unless the owner deliberately sets
/// this to `1` — an agent that can read tool output should never find
/// the wallet uncapped merely because nobody configured caps.
pub const ALLOW_UNCAPPED_SEND_ENV: &str = "XMRTUI_ALLOW_UNCAPPED_SEND";

/// Limits on what one front end may send, set by the wallet's owner and
/// never by the caller. `None` for a field is unlimited there; the MCP
/// server reads these from `XMRTUI_MAX_SEND` / `XMRTUI_DAILY_CAP` (XMR
/// decimals) so an agent that holds the server cannot drain the wallet
/// in one call or one afternoon. A cap of `0` refuses every send. The
/// MCP server treats "neither cap set" as refuse-all unless
/// [`ALLOW_UNCAPPED_SEND_ENV`] is `1` (see `from_env`).
///
/// The check is pure and lives here, next to the payment validation logic, so the
/// TUI inherits the same policy if it ever chooses to read the env.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpendCaps {
    pub per_send: Option<u64>,
    pub daily: Option<u64>,
}

/// True only when the owner deliberately opted into uncapped MCP
/// sends (`XMRTUI_ALLOW_UNCAPPED_SEND=1`).
pub fn uncapped_allowed() -> bool {
    std::env::var(ALLOW_UNCAPPED_SEND_ENV).ok().as_deref() == Some("1")
}

impl SpendCaps {
    /// Pure decision behind [`Self::from_env`]'s fail-closed branch so
    /// it can be tested without touching the process environment.
    pub fn resolve(
        per_send: Result<Option<u64>, String>,
        daily: Result<Option<u64>, String>,
        allow_uncapped: bool,
    ) -> Result<Self, String> {
        let caps = Self {
            per_send: per_send?,
            daily: daily?,
        };
        if caps.fully_unset() && !allow_uncapped {
            return Ok(Self {
                per_send: Some(0),
                daily: None,
            });
        }
        Ok(caps)
    }

    /// Parse one cap variable. Empty/unset is unlimited (subject to
    /// `from_env`'s fail-closed rule); a value that is not an XMR
    /// amount (or overflows) is an error the caller surfaces, never
    /// a silent zero.
    fn parse_var(name: &str) -> Result<Option<u64>, String> {
        match std::env::var(name) {
            Err(_) => Ok(None),
            Ok(raw) => {
                let raw = raw.trim();
                if raw.is_empty() {
                    Ok(None)
                } else {
                    parse_xmr(raw).map(Some).map_err(|e| format!("{name}: {e}"))
                }
            }
        }
    }

    pub fn fully_unset(&self) -> bool {
        self.per_send.is_none() && self.daily.is_none()
    }

    /// Both caps from the environment: `XMRTUI_MAX_SEND` (per send) and
    /// `XMRTUI_DAILY_CAP` (rolling 24 hours, broadcast sends only).
    ///
    /// Fail-closed for the MCP server: with neither variable set, the
    /// caps are returned as a refusal (`per_send: Some(0)`) unless the
    /// owner opted in with `XMRTUI_ALLOW_UNCAPPED_SEND=1`. A malformed
    /// value is still a hard error, which the server turns into a
    /// refusal of every spend.
    ///
    /// # Errors
    /// Either variable is set but is not a valid XMR amount.
    pub fn from_env() -> Result<Self, String> {
        let caps = Self {
            per_send: Self::parse_var("XMRTUI_MAX_SEND")?,
            daily: Self::parse_var("XMRTUI_DAILY_CAP")?,
        };
        if caps.fully_unset() && !uncapped_allowed() {
            // Refuse-all sentinel; `check` names XMRTUI_MAX_SEND.
            return Ok(Self {
                per_send: Some(0),
                daily: None,
            });
        }
        Ok(caps)
    }

    /// What `history` says was sent in the window ending at `now`
    /// (Unix seconds). Only rows that are still in history count:
    /// pending sends keep their broadcast time, mined rows are dated
    /// by the block-time repair, and a send the network dropped is
    /// removed from history — so refused, failed and dropped attempts
    /// never consume the allowance. Duplicate rows for one transaction
    /// (a rescan can rebuild one beside the recorded send) count once.
    pub fn sent_in_window(&self, history: &[HistoryEntry], now: u64) -> u64 {
        let floor = now.saturating_sub(SPEND_WINDOW_SECS);
        let mut seen: HashSet<[u8; 32]> = HashSet::new();
        let mut total: u64 = 0;
        for h in history {
            if h.kind != EntryKind::Out || h.time == 0 || h.time < floor || h.time > now {
                continue;
            }
            if seen.insert(h.tx_hash) {
                total = total.saturating_add(h.amount.saturating_add(h.fee.unwrap_or(0)));
            }
        }
        total
    }

    /// Refuse `amount` if it breaks either cap. `history` + `now` are
    /// only consulted when a daily cap is set. Refusals name the cap
    /// (and its variable) so the caller can report exactly why.
    ///
    /// # Errors
    /// The amount exceeds the per-send cap, or would push the rolling
    /// daily total over the daily cap.
    pub fn check(&self, amount: u64, history: &[HistoryEntry], now: u64) -> Result<(), String> {
        if let Some(cap) = self.per_send {
            if amount > cap {
                return Err(format!(
                    "{} XMR exceeds the per-send cap of {} XMR (XMRTUI_MAX_SEND)",
                    format_xmr_short(amount),
                    format_xmr_short(cap)
                ));
            }
        }
        if let Some(cap) = self.daily {
            let spent = self.sent_in_window(history, now);
            if amount.checked_add(spent).is_none_or(|t| t > cap) {
                return Err(format!(
                    "daily cap reached: {} XMR sent in the last 24h + {} XMR would exceed the {} XMR daily cap (XMRTUI_DAILY_CAP)",
                    format_xmr_short(spent),
                    format_xmr_short(amount),
                    format_xmr_short(cap)
                ));
            }
        }
        Ok(())
    }
}

/// Whether one output is available to a sweep: unspent, past the
/// 10-block lock, not frozen, and — when a bound is set — no larger
/// than it.
pub fn sweep_takes(
    amount: u64,
    seen_height: u64,
    spent: bool,
    frozen: bool,
    tip: u64,
    below: Option<u64>,
) -> bool {
    !spent && !frozen && seen_height + UNLOCK_WINDOW <= tip && below.is_none_or(|b| amount <= b)
}

/// The outputs a sweep may draw on, oldest first. Age first because a
/// sweep is emptying the wallet, not proving a point about which coins
/// to spend. Frozen outputs stay behind: freezing is how a person keeps
/// a coin out of every automatic spend, a sweep included.
pub fn sweep_candidates(wallet: &OpenWallet, tip: u64, below: Option<u64>) -> Vec<usize> {
    sweep_candidates_from(wallet, tip, below, SendSource::Aggregate)
}

/// The same candidate list narrowed to outputs on `source`.
pub fn sweep_candidates_from(
    wallet: &OpenWallet,
    tip: u64,
    below: Option<u64>,
    source: SendSource,
) -> Vec<usize> {
    let mut idxs: Vec<usize> = wallet
        .outputs
        .iter()
        .enumerate()
        .filter(|(_, o)| {
            source.matches_tag(o.subaddress_tag())
                && sweep_takes(
                    o.amount,
                    o.seen_height,
                    o.spent,
                    wallet.is_frozen(&o.key_image),
                    tip,
                    below,
                )
        })
        .map(|(i, _)| i)
        .collect();
    idxs.sort_by_key(|&i| wallet.outputs[i].seen_height);
    idxs
}

/// The outputs a one-transaction sweep may draw on: unspent, unlocked,
/// not frozen, and created by `tx_hash`. All outputs of that transaction
/// go together — a payment split across outputs is still one payment.
pub fn sweep_tx_candidates(wallet: &OpenWallet, tx_hash: &[u8; 32], tip: u64) -> Vec<usize> {
    sweep_tx_candidates_from(wallet, tx_hash, tip, SendSource::Aggregate)
}

/// The one-transaction sweep narrowed to outputs on `source`.
pub fn sweep_tx_candidates_from(
    wallet: &OpenWallet,
    tx_hash: &[u8; 32],
    tip: u64,
    source: SendSource,
) -> Vec<usize> {
    let mut idxs: Vec<usize> = wallet
        .outputs
        .iter()
        .enumerate()
        .filter(|(_, o)| {
            source.matches_tag(o.subaddress_tag())
                && o.output.transaction() == *tx_hash
                && sweep_takes(
                    o.amount,
                    o.seen_height,
                    o.spent,
                    wallet.is_frozen(&o.key_image),
                    tip,
                    None,
                )
        })
        .map(|(i, _)| i)
        .collect();
    idxs.sort_by_key(|&i| wallet.outputs[i].seen_height);
    idxs
}

/// Turn picked key images into output indices for an explicit send.
///
/// Picking is the promise that exactly these coins fund the transaction,
/// so anything that would silently change the set is an error instead: an
/// output that is gone, young, spent or frozen means the screen was
/// describing a wallet the build cannot see.
pub fn picked_indexes(
    wallet: &OpenWallet,
    picked: &[[u8; 32]],
    tip: u64,
) -> Result<Vec<usize>, String> {
    if picked.is_empty() {
        return Err(
            "no outputs picked — press s on /outputs, or esc for automatic selection".to_string(),
        );
    }
    let mut idxs = Vec::with_capacity(picked.len());
    for key_image in picked {
        let Some(&i) = wallet.key_images.get(key_image) else {
            return Err("a picked output is not in this wallet any more".to_string());
        };
        let o = &wallet.outputs[i];
        if o.spent {
            return Err("a picked output has already been spent".to_string());
        }
        if o.seen_height + UNLOCK_WINDOW > tip {
            return Err("a picked output is still locked (10-block lock)".to_string());
        }
        if wallet.is_frozen(key_image) {
            return Err("a picked output is frozen — press f on /outputs to thaw it".to_string());
        }
        idxs.push(i);
    }
    idxs.sort_unstable();
    Ok(idxs)
}

/// What a sweep leaves to send once the fee is taken. A sweep has no
/// change, so the amount and the fee have to add up to the inputs to the
/// piconero — anything left over is change nobody asked for.
pub fn swept_total(inputs_sum: u64, fee: u64) -> Option<u64> {
    inputs_sum.checked_sub(fee).filter(|a| *a > 0)
}

/// A sweep fee more than a tenth above its quote is a bug in the amount
/// solving, not a fee: the difference goes to the miner.
pub fn sweep_fee_sane(quoted: u64, exact: u64) -> bool {
    exact <= quoted.saturating_mul(11) / 10
}

/// Build a transaction for a fixed input set. Split out from
/// [`signable_for`] because a sweep has to rebuild the same inputs at
/// several amounts before the fee and the amount agree.
async fn build_with(
    daemon: &Daemon,
    wallet: &OpenWallet,
    idxs: &[usize],
    payments: &[(MoneroAddress, u64)],
    change: Change,
    tip: u64,
    fee_rate: FeeRate,
) -> Result<SignableTransaction, String> {
    let view_bytes: [u8; 32] = wallet.keys.view.to_bytes();
    let mut rng = OsRng;
    let mut inputs = Vec::with_capacity(idxs.len());
    for &i in idxs {
        let out = wallet.outputs[i].output.clone();
        let with_decoys = OutputWithDecoys::new(&mut rng, daemon, RING_LEN, tip as usize, out)
            .await
            .map_err(|e| format!("decoys: {e}"))?;
        inputs.push(with_decoys);
    }
    SignableTransaction::new(
        RctType::ClsagBulletproofPlus,
        Zeroizing::new(view_bytes),
        inputs,
        payments.to_vec(),
        change,
        vec![],
        fee_rate,
    )
    .map_err(|e| e.to_string())
}

/// Build the transaction without signing it. The input set is the same
/// one [`build_and_send`] would pick under the same tip, so the fee this
/// reports is the fee that will be paid — the size of a transaction does
/// not depend on which decoys were drawn.
fn source_change(wallet: &OpenWallet, source: SendSource) -> Change {
    Change::new(wallet.keys.view_pair(), source.change_index())
}

async fn signable_for(
    daemon: &Daemon,
    wallet: &OpenWallet,
    payments: &[(MoneroAddress, u64)],
    tip: u64,
    priority: FeePriority,
    picked: Option<&[[u8; 32]]>,
    source: SendSource,
) -> Result<(SignableTransaction, Vec<usize>), String> {
    let unlocked = wallet
        .outputs
        .iter()
        .filter(|o| {
            !o.spent
                && source.matches_tag(o.subaddress_tag())
                && o.seen_height + UNLOCK_WINDOW <= tip
        })
        .count();
    let mut candidates: Vec<usize> = match picked {
        // An explicit pick is the whole input set: adding another output
        // would be the coin control the user just turned down.
        Some(keys) => {
            let idxs = picked_indexes(wallet, keys, tip)?;
            if idxs
                .iter()
                .any(|&i| !source.matches_tag(wallet.outputs[i].subaddress_tag()))
            {
                return Err(format!(
                    "a picked output is not on {} — pick coins on that address or clear the source",
                    source.label()
                ));
            }
            let fee_rate = daemon
                .fee_rate(priority)
                .await
                .map_err(|e| format!("fee rate: {e}"))?;
            let signable = build_with(
                daemon,
                wallet,
                &idxs,
                payments,
                source_change(wallet, source),
                tip,
                fee_rate,
            )
            .await
            .map_err(|e| format!("the picked outputs cannot cover this send: {e}"))?;
            return Ok((signable, idxs));
        }
        None => wallet
            .outputs
            .iter()
            .enumerate()
            .filter(|(_, o)| {
                !o.spent
                    && source.matches_tag(o.subaddress_tag())
                    && !wallet.is_frozen(&o.key_image)
                    && o.seen_height + UNLOCK_WINDOW <= tip
            })
            .map(|(i, _)| i)
            .collect(),
    };
    candidates.sort_by_key(|&i| wallet.outputs[i].seen_height);
    if candidates.is_empty() {
        return Err(if unlocked > 0 {
            format!("all {unlocked} unlocked outputs are frozen — press f on /outputs to thaw one")
        } else if source == SendSource::Aggregate {
            "no unlocked outputs (wait 10 blocks after receiving)".to_string()
        } else {
            format!(
                "no unlocked outputs on {} (wait 10 blocks after receiving)",
                source.label()
            )
        });
    }

    let fee_rate = daemon
        .fee_rate(priority)
        .await
        .map_err(|e| format!("fee rate: {e}"))?;

    let change = source_change(wallet, source);
    let mut n = 2.min(candidates.len());
    loop {
        let idxs = &candidates[..n];
        match build_with(
            daemon,
            wallet,
            idxs,
            payments,
            change.clone(),
            tip,
            fee_rate,
        )
        .await
        {
            Ok(signable) => return Ok((signable, idxs.to_vec())),
            Err(e) => {
                if n < candidates.len() {
                    n += 1; // maybe just needs more inputs (fee coverage)
                    continue;
                }
                return Err(format!("build: {e}"));
            }
        }
    }
}

/// A send that has been built but not signed. Keeping it means the
/// review and the broadcast are the same transaction: the fee shown is
/// the fee paid, not another build's idea of it.
pub struct SendDraft {
    pub estimate: FeeEstimate,
    idxs: Vec<usize>,
    signable: SignableTransaction,
}

/// Build the transaction without signing or publishing anything. The
/// same checks `build_and_send` makes up front are made here, so a review
/// that quotes a fee is a review that can be broadcast.
pub async fn draft_send(
    daemon: &Daemon,
    wallet: &OpenWallet,
    payments: &[(MoneroAddress, u64)],
    tip: u64,
    priority: FeePriority,
    picked: Option<&[[u8; 32]]>,
) -> Result<SendDraft, String> {
    draft_send_from(
        daemon,
        wallet,
        payments,
        tip,
        priority,
        picked,
        SendSource::Aggregate,
    )
    .await
}

/// [`draft_send`] from a chosen address: only outputs on `source` fund
/// the transaction and change returns to that same address.
pub async fn draft_send_from(
    daemon: &Daemon,
    wallet: &OpenWallet,
    payments: &[(MoneroAddress, u64)],
    tip: u64,
    priority: FeePriority,
    picked: Option<&[[u8; 32]]>,
    source: SendSource,
) -> Result<SendDraft, String> {
    if wallet.is_partial() {
        return Err("wallet is still backfilling history — wait for it to finish".to_string());
    }
    wallet.validate_send_source(source)?;
    check_payments(payments)?;
    let (signable, idxs) =
        signable_for(daemon, wallet, payments, tip, priority, picked, source).await?;
    let fee = signable.necessary_fee();
    let total = payment_total(payments);
    let inputs_sum: u64 = idxs
        .iter()
        .map(|&i| wallet.outputs[i].amount)
        .fold(0u64, u64::saturating_add);
    Ok(SendDraft {
        estimate: fee_estimate(fee, total, inputs_sum, idxs.len()),
        idxs,
        signable,
    })
}

/// Build the transaction that empties the wallet: everything unlocked
/// (or everything at or below `below`) to one address.
///
/// The amount cannot be typed, because it is the inputs minus the fee,
/// and the fee is the weight of the transaction spending those inputs.
/// So the two are solved together: price the input set with a build that
/// has change, then pay `inputs − fee` and rebuild until the build leaves
/// nothing over. Monero requires two outputs, so the sweep carries a
/// zero-amount change output — structurally change, worth nothing.
pub async fn draft_sweep(
    daemon: &Daemon,
    wallet: &OpenWallet,
    dest: MoneroAddress,
    tip: u64,
    priority: FeePriority,
    below: Option<u64>,
) -> Result<SendDraft, String> {
    draft_sweep_from(
        daemon,
        wallet,
        dest,
        tip,
        priority,
        below,
        SendSource::Aggregate,
    )
    .await
}

/// [`draft_sweep`] from a chosen address: only that address's outputs
/// are swept and the zero-amount change output stays on it.
pub async fn draft_sweep_from(
    daemon: &Daemon,
    wallet: &OpenWallet,
    dest: MoneroAddress,
    tip: u64,
    priority: FeePriority,
    below: Option<u64>,
    source: SendSource,
) -> Result<SendDraft, String> {
    if wallet.is_partial() {
        // An output the backfill has not reached yet would not be in the
        // input set, and a sweep that misses one either fails on the
        // daemon or eats the remainder in fee.
        return Err(
            "wallet is still backfilling history — a sweep now could miss an old output"
                .to_string(),
        );
    }
    wallet.validate_send_source(source)?;
    let idxs = sweep_candidates_from(wallet, tip, below, source);
    if idxs.is_empty() {
        let frozen = wallet.frozen_balance();
        let on = if source == SendSource::Aggregate {
            String::new()
        } else {
            format!(" on {}", source.label())
        };
        return Err(match (below, frozen > 0) {
            (Some(b), _) => format!("nothing unlocked at or below {}{on}", format_xmr(b)),
            (None, true) if source == SendSource::Aggregate => {
                format!("no outputs to sweep — {} XMR is frozen", format_xmr(frozen))
            }
            (None, true) => format!(
                "no outputs to sweep{on} — {} XMR is frozen",
                format_xmr(frozen)
            ),
            (None, false) => format!("no unlocked outputs to sweep{on} (10-block lock)"),
        });
    }
    draft_sweep_idxs(daemon, wallet, dest, tip, priority, idxs, source).await
}

/// Sweep only the outputs created by one transaction to `dest`, with no
/// change. The same solver as [`draft_sweep`], with the input set chosen
/// by the payment that funded it instead of the whole wallet.
pub async fn draft_sweep_tx(
    daemon: &Daemon,
    wallet: &OpenWallet,
    dest: MoneroAddress,
    tx_hash: &[u8; 32],
    tip: u64,
    priority: FeePriority,
) -> Result<SendDraft, String> {
    draft_sweep_tx_from(
        daemon,
        wallet,
        dest,
        tx_hash,
        tip,
        priority,
        SendSource::Aggregate,
    )
    .await
}

/// [`draft_sweep_tx`] from a chosen address.
pub async fn draft_sweep_tx_from(
    daemon: &Daemon,
    wallet: &OpenWallet,
    dest: MoneroAddress,
    tx_hash: &[u8; 32],
    tip: u64,
    priority: FeePriority,
    source: SendSource,
) -> Result<SendDraft, String> {
    if wallet.is_partial() {
        return Err(
            "wallet is still backfilling history — a sweep now could miss an old output"
                .to_string(),
        );
    }
    wallet.validate_send_source(source)?;
    let idxs = sweep_tx_candidates_from(wallet, tx_hash, tip, source);
    if idxs.is_empty() {
        let mine: Vec<&StoredOutput> = wallet
            .outputs
            .iter()
            .filter(|o| {
                o.output.transaction() == *tx_hash && source.matches_tag(o.subaddress_tag())
            })
            .collect();
        let on = if source == SendSource::Aggregate {
            String::new()
        } else {
            format!(" on {}", source.label())
        };
        let msg = if mine.is_empty() {
            format!("no output from that transaction is in this wallet{on}")
        } else if mine.iter().all(|o| o.spent) {
            format!("the output from that transaction{on} is already spent")
        } else if mine.iter().any(|o| wallet.is_frozen(&o.key_image)) {
            format!(
                "the output from that transaction{on} is frozen — press f on /outputs to thaw it"
            )
        } else {
            format!("the output from that transaction{on} is still locked (10-block lock)")
        };
        return Err(msg);
    }
    draft_sweep_idxs(daemon, wallet, dest, tip, priority, idxs, source).await
}

/// Solve a sweep for a fixed input set: price the set with a build that
/// has change, then pay `inputs − fee` and rebuild until nothing is left
/// over. Shared by the whole-wallet and single-transaction sweeps.
async fn draft_sweep_idxs(
    daemon: &Daemon,
    wallet: &OpenWallet,
    dest: MoneroAddress,
    tip: u64,
    priority: FeePriority,
    idxs: Vec<usize>,
    source: SendSource,
) -> Result<SendDraft, String> {
    let inputs_sum: u64 = idxs
        .iter()
        .map(|&i| wallet.outputs[i].amount)
        .fold(0u64, u64::saturating_add);
    let fee_rate = daemon
        .fee_rate(priority)
        .await
        .map_err(|e| format!("fee rate: {e}"))?;
    // A build with change prices this input set; the payment is a number
    // the inputs plainly cover, so the quote can be read from it. The
    // weight does not depend on how much is being paid.
    let quoted = build_with(
        daemon,
        wallet,
        &idxs,
        &[(dest, inputs_sum / 2)],
        source_change(wallet, source),
        tip,
        fee_rate,
    )
    .await
    .map_err(|e| format!("build: {e}"))?;
    let expected = quoted.necessary_fee();
    let Some(mut amount) = swept_total(inputs_sum, expected) else {
        return Err(format!(
            "the fee {} is more than the wallet holds",
            format_xmr(expected)
        ));
    };
    let mut solved = None;
    for _ in 0..5 {
        let build = build_with(
            daemon,
            wallet,
            &idxs,
            &[(dest, amount)],
            source_change(wallet, source),
            tip,
            fee_rate,
        )
        .await;
        let Ok(tx) = build else { break };
        let fee = tx.necessary_fee();
        if amount.saturating_add(fee) == inputs_sum {
            solved = Some((tx, fee));
            break;
        }
        // The fee moved with the amount (or the build rounded it); solve
        // again from the fee this build actually reports.
        match swept_total(inputs_sum, fee) {
            Some(next) if next != amount => amount = next,
            _ => break,
        }
    }
    let Some((signable, fee)) = solved else {
        return Err("could not price a sweep that leaves no change — try again".to_string());
    };
    if !sweep_fee_sane(expected, fee) {
        return Err(format!(
            "sweep fee {} is more than a tenth above the {} quote",
            format_xmr(fee),
            format_xmr(expected)
        ));
    }
    Ok(SendDraft {
        estimate: fee_estimate(fee, amount, inputs_sum, idxs.len()),
        idxs,
        signable,
    })
}

/// Sign a draft and publish it.
pub async fn send_draft(
    daemon: &Daemon,
    wallet: &mut OpenWallet,
    draft: SendDraft,
    payments: &[(MoneroAddress, u64)],
) -> Result<SendResult, String> {
    sign_and_publish(daemon, wallet, draft, payments).await
}

/// Build, sign and publish. Selects the 2 oldest unlocked outputs
/// (wallet2-like), adding more only if the build won't cover amount+fee.
pub async fn build_and_send(
    daemon: &Daemon,
    wallet: &mut OpenWallet,
    payments: &[(MoneroAddress, u64)],
    tip: u64,
    priority: FeePriority,
) -> Result<SendResult, String> {
    build_and_send_from(
        daemon,
        wallet,
        payments,
        tip,
        priority,
        SendSource::Aggregate,
    )
    .await
}

/// [`build_and_send`] from a chosen address.
pub async fn build_and_send_from(
    daemon: &Daemon,
    wallet: &mut OpenWallet,
    payments: &[(MoneroAddress, u64)],
    tip: u64,
    priority: FeePriority,
    source: SendSource,
) -> Result<SendResult, String> {
    let draft = draft_send_from(daemon, wallet, payments, tip, priority, None, source).await?;
    send_draft(daemon, wallet, draft, payments).await
}

/// The per-transaction secret key behind a proof.
///
/// monero-wallet derives the key from the outgoing view key and the exact
/// inputs, so it is not state this wallet forgot to keep: the same key
/// can be re-derived here and attached to the history row. Index order
/// does not matter — the key iterator sorts the inputs itself.
fn proof_key(wallet: &OpenWallet, idxs: &[usize]) -> Option<[u8; 32]> {
    let view = Zeroizing::new(wallet.keys.view.to_bytes());
    let inputs = idxs
        .iter()
        .map(|&i| {
            let out = &wallet.outputs[i].output;
            (out.key(), out.commitment().commit())
        })
        .collect();
    let key = TransactionKeys::new(&view, inputs).next()?;
    let mut bytes = Vec::with_capacity(32);
    key.write(&mut bytes).ok()?;
    bytes.try_into().ok()
}

/// What a checked tx key proves: the amount paid to one address in one
/// transaction, and how settled the chain says it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TxKeyCheck {
    pub amount: u64,
    /// `None` while the transaction is still in the mempool.
    pub height: Option<u64>,
    pub confirmations: u64,
}

/// Check `<txid> <tx key> <address>` against the chain.
///
/// This is the recipient's side of a tx key, without their wallet: the
/// key and the address together are enough to re-derive each output's
/// shared secret, recognize the outputs that belong to the address, and
/// decrypt their amounts. The commitment check means a forged key can
/// not make an amount up — the chain's commitment has to open to the
/// same value.
pub async fn check_tx_key(
    daemon: &Daemon,
    daemon_url: &str,
    txid: &str,
    tx_key: &str,
    address: &str,
    network: Network,
) -> Result<TxKeyCheck, String> {
    let mut txid_bytes = [0u8; 32];
    hex::decode_to_slice(txid.trim(), &mut txid_bytes)
        .map_err(|_| "the transaction id must be 32 bytes of hex".to_string())?;
    let mut key_bytes = [0u8; 32];
    hex::decode_to_slice(tx_key.trim(), &mut key_bytes)
        .map_err(|_| "the tx key must be 32 bytes of hex".to_string())?;
    let tx_key = Scalar::read(&mut key_bytes.as_slice())
        .map_err(|_| "the tx key is not a valid scalar".to_string())?;
    let address =
        MoneroAddress::from_str(network, address.trim()).map_err(|e| format!("address: {e}"))?;

    let tx = ProvidesTransactions::transaction(daemon, txid_bytes)
        .await
        .map_err(|e| format!("transaction {}: {e}", hex::encode(txid_bytes)))?;
    let base = match &tx {
        Transaction::V2 {
            proofs: Some(proofs),
            ..
        } => Some(&proofs.base),
        _ => None,
    };
    let (amount, matched) = check_tx_outputs(tx.prefix(), base, &address, tx_key);
    if matched == 0 {
        return Err("the key and address do not match any output in this transaction".to_string());
    }

    let height = transaction_chain_height(daemon_url, &hex::encode(txid_bytes)).await?;
    let tip = ProvidesBlockchainMeta::latest_block_number(daemon)
        .await
        .map_err(|e| format!("chain height: {e}"))? as u64;
    let confirmations = height
        .map(|h| tip.saturating_sub(h).saturating_add(1))
        .unwrap_or(0);
    Ok(TxKeyCheck {
        amount,
        height,
        confirmations,
    })
}

/// The shared secret for output `o`, the same derivation a scanner does
/// for every output of a transaction. A guaranteed address prepends the
/// transaction's input uniqueness, which is why it is passed in.
fn tx_shared_key(
    ecdh: &curve25519_dalek::EdwardsPoint,
    o: usize,
    uniqueness: Option<[u8; 32]>,
) -> Scalar {
    // 8Ra
    let mut data = Vec::with_capacity(40);
    data.extend_from_slice(&ecdh.mul_by_cofactor().compress().to_bytes());
    VarInt::write(&o, &mut data).expect("a Vec never fails to write");
    // Hs(uniqueness || 8Ra || o)
    let data = match uniqueness {
        Some(u) => [u.as_slice(), data.as_slice()].concat(),
        None => data,
    };
    Scalar::hash(data)
}

/// `Hs("uniqueness" || inputs)` for guaranteed addresses.
fn tx_uniqueness(inputs: &[Input]) -> [u8; 32] {
    let mut data = b"uniqueness".to_vec();
    for input in inputs {
        match input {
            Input::Gen(height) => {
                VarInt::write(height, &mut data).expect("a Vec never fails to write");
            }
            Input::ToKey { key_image, .. } => data.extend_from_slice(&key_image.to_bytes()),
        }
    }
    keccak256(data)
}

/// The amount committed to by one RingCT amount, opening the mask the
/// same way a scanner does.
fn tx_output_commitment(shared: Scalar, amount: &EncryptedAmount) -> Commitment {
    let shared_bytes = <[u8; 32]>::from(shared);
    match amount {
        EncryptedAmount::Original { mask, amount } => {
            let mask_shared = <[u8; 32]>::from(Scalar::hash(shared_bytes));
            let mask_shared = curve25519_dalek::Scalar::from_bytes_mod_order(mask_shared);
            let amount_shared = curve25519_dalek::Scalar::from_bytes_mod_order(<[u8; 32]>::from(
                Scalar::hash(mask_shared.to_bytes()),
            ));
            let mask = curve25519_dalek::Scalar::from_bytes_mod_order(*mask) - mask_shared;
            let amount = curve25519_dalek::Scalar::from_bytes_mod_order(*amount) - amount_shared;
            Commitment::new(
                Scalar::from(mask),
                u64::from_le_bytes(amount.to_bytes()[..8].try_into().expect("8 bytes")),
            )
        }
        EncryptedAmount::Compact { amount } => {
            let mut mask_preimage = b"commitment_mask".to_vec();
            mask_preimage.extend_from_slice(&shared_bytes);
            let mask = Scalar::from(curve25519_dalek::Scalar::from_bytes_mod_order(keccak256(
                mask_preimage,
            )));
            let mut amount_preimage = b"amount".to_vec();
            amount_preimage.extend_from_slice(&shared_bytes);
            let amount_mask = keccak256(amount_preimage);
            let amount = u64::from_le_bytes(*amount)
                ^ u64::from_le_bytes(amount_mask[..8].try_into().expect("8 bytes"));
            Commitment::new(mask, amount)
        }
    }
}

/// Sum the outputs an address can spend under one tx key, checking each
/// commitment so a bad key cannot invent an amount.
fn check_tx_outputs(
    prefix: &TransactionPrefix,
    base: Option<&RctBase>,
    address: &MoneroAddress,
    tx_key: Scalar,
) -> (u64, usize) {
    let ecdh = address.view().into() * tx_key.into();
    let uniqueness = address
        .kind()
        .is_guaranteed()
        .then(|| tx_uniqueness(&prefix.inputs));
    let spend = address.spend().into();
    let mut total = 0u64;
    let mut matched = 0usize;
    for (o, output) in prefix.outputs.iter().enumerate() {
        let Some(key) = output.key.decompress() else {
            continue;
        };
        let shared = tx_shared_key(&ecdh, o, uniqueness);
        // P = Hs(8Ra || o)G + B
        let expected = curve25519_dalek::constants::ED25519_BASEPOINT_POINT * shared.into() + spend;
        if expected.compress().to_bytes() != key.compress().to_bytes() {
            continue;
        }
        let amount = match (output.amount, base) {
            // A pre-RingCT transaction states its amount in the clear.
            (Some(amount), _) => amount,
            (None, Some(base)) => {
                let Some(encrypted) = base.encrypted_amounts.get(o) else {
                    continue;
                };
                let commitment = tx_output_commitment(shared, encrypted);
                // The chain committed to this amount; a key that opens
                // the commitment is the one that can spend the output.
                if base.commitments.get(o).map(|c| c.to_bytes())
                    != Some(commitment.commit().compress().to_bytes())
                {
                    continue;
                }
                commitment.amount
            }
            (None, None) => continue,
        };
        total = total.saturating_add(amount);
        matched += 1;
    }
    (total, matched)
}

/// Sign a built transaction, publish it, and record it. Shared by the
/// headless path and the review screen so both sign the same bytes.
async fn sign_and_publish(
    daemon: &Daemon,
    wallet: &mut OpenWallet,
    draft: SendDraft,
    payments: &[(MoneroAddress, u64)],
) -> Result<SendResult, String> {
    let SendDraft {
        estimate,
        idxs,
        signable,
    } = draft;
    let fee = estimate.fee;
    let tx_key = proof_key(wallet, &idxs);
    let spend_scalar = Zeroizing::new(Scalar::from(*wallet.keys.spend));
    let mut rng = OsRng;

    let tx = signable
        .sign(&mut rng, &spend_scalar)
        .map_err(|e| format!("sign: {e}"))?;
    let hash = tx.hash();
    daemon
        .publish_transaction(&tx)
        .await
        .map_err(|e| format!("publish: {e}"))?;
    let inputs_sum: u64 = idxs
        .iter()
        .map(|&i| wallet.outputs[i].amount)
        .fold(0u64, u64::saturating_add);
    for &i in &idxs {
        wallet.outputs[i].spent = true;
    }
    // Which address the money left from, when the inputs all
    // came from one: a spend that draws on several has no
    // single answer, and the tag falls back to `main` rather
    // than naming one of them as if it were the source.
    let mut sources = idxs.iter().map(|&i| wallet.outputs[i].subaddress_tag());
    let common = sources.next().flatten();
    let subaddress = if sources.all(|s| s == common) {
        common
    } else {
        None
    };
    // Height 0 means pending: the tip this was built against is not the
    // block that mines it, and writing that tip would show a payment as
    // confirmed a block before the chain has it. The scan fills in the
    // height and time when it finds the hash in a block.
    // One label for the whole transaction: the rows are not separate
    // history entries, because the chain saw one transaction.
    let label = match payments {
        [(addr, _)] => format!("sent to {addr}"),
        many => format!("sent to {} recipients", many.len()),
    };
    wallet.history.push(HistoryEntry {
        kind: EntryKind::Out,
        height: 0,
        amount: payment_total(payments),
        tx_hash: hash,
        label,
        subaddress,
        // The broadcast moment, not a block time. A pending row has no
        // block to date it; this is what tells a later reconciliation
        // how long the transaction has had to reach a block or the pool.
        time: now_unix(),
        fee: Some(fee),
        hex: Some(hex::encode(tx.serialize())),
        note: None,
    });
    if let Some(key) = tx_key {
        wallet.tx_keys.insert(hash, key);
    }
    Ok(SendResult {
        tx_hash: hash,
        inputs_sum,
        n_inputs: idxs.len(),
        fee,
    })
}

// --- encrypted store ----------------------------------------------------

fn network_byte(n: Network) -> u8 {
    match n {
        Network::Mainnet => 0,
        Network::Stagenet => 1,
        Network::Testnet => 2,
    }
}

fn network_from_byte(b: u8) -> Result<Network, String> {
    match b {
        0 => Ok(Network::Mainnet),
        1 => Ok(Network::Stagenet),
        2 => Ok(Network::Testnet),
        _ => Err("unknown network byte".to_string()),
    }
}

fn default_kdf_params() -> (u32, u32, u32) {
    #[cfg(test)]
    {
        (256, 1, 1)
    }
    #[cfg(not(test))]
    {
        (ARGON2_M_COST_KIB, ARGON2_T_COST, ARGON2_P_COST)
    }
}

fn argon_key(
    password: &str,
    salt: &[u8; 16],
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
) -> Result<[u8; 32], String> {
    if m_cost == 0
        || m_cost > MAX_ARGON2_M_COST_KIB
        || t_cost == 0
        || t_cost > MAX_ARGON2_T_COST
        || p_cost == 0
        || p_cost > MAX_ARGON2_P_COST
    {
        return Err("unsupported argon2 parameters in wallet header".to_string());
    }
    let params =
        Params::new(m_cost, t_cost, p_cost, Some(32)).map_err(|e| format!("argon2 params: {e}"))?;
    let mut key = [0u8; 32];
    crate::mlock_slice(&key);
    let res = Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| format!("argon2: {e}"));
    if let Err(e) = res {
        key.zeroize();
        crate::munlock_slice(&key);
        return Err(e);
    }
    Ok(key)
}

fn default_dir() -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xmrtui")
        .join("wallets")
}

pub fn default_file(name: &str) -> PathBuf {
    default_dir().join(format!("{name}.xmrw"))
}

/// Wallet names in `~/.xmrtui/wallets`, sorted, without the extension.
/// A missing directory is not an error — it just means no wallets yet.
pub fn list_wallets() -> Vec<String> {
    list_wallets_in(&default_dir())
}

fn list_wallets_in(dir: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter_map(|n| n.strip_suffix(".xmrw").map(str::to_string))
        .collect();
    names.sort();
    names
}

fn put_u64(v: &mut Vec<u8>, x: u64) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn get_u64(b: &[u8], pos: &mut usize) -> Result<u64, String> {
    if *pos + 8 > b.len() {
        return Err("wallet file truncated".to_string());
    }
    let mut arr = [0u8; 8];
    arr.copy_from_slice(&b[*pos..*pos + 8]);
    *pos += 8;
    Ok(u64::from_le_bytes(arr))
}

pub fn save(wallet: &OpenWallet) -> Result<(), String> {
    if wallet.file.as_os_str().is_empty() {
        return Err("no wallet file set".to_string());
    }
    let mut p = Zeroizing::new(Vec::new());
    p.push(network_byte(wallet.network));
    put_u64(&mut p, wallet.restore_height);
    put_u64(&mut p, wallet.scanned);
    p.extend_from_slice(&wallet.keys.spend.to_bytes());
    p.extend_from_slice(&wallet.keys.view.to_bytes());
    put_u64(&mut p, wallet.outputs.len() as u64);
    for o in &wallet.outputs {
        let ser = o.output.serialize();
        put_u64(&mut p, ser.len() as u64);
        p.extend_from_slice(&ser);
        put_u64(&mut p, o.amount);
        put_u64(&mut p, o.seen_height);
        p.push(o.spent as u8);
        p.extend_from_slice(&o.key_image);
    }
    put_u64(&mut p, wallet.seen_keys.len() as u64);
    for k in &wallet.seen_keys {
        p.extend_from_slice(k);
    }
    put_u64(&mut p, wallet.history.len() as u64);
    for h in &wallet.history {
        p.push(match h.kind {
            EntryKind::In => 0,
            EntryKind::Out => 1,
        });
        put_u64(&mut p, h.height);
        put_u64(&mut p, h.amount);
        p.extend_from_slice(&h.tx_hash);
        put_u64(&mut p, h.label.len() as u64);
        p.extend_from_slice(h.label.as_bytes());
    }
    // A pending restore hint rides after the history as a length-prefixed
    // string. Files written before it existed just end here, so no magic
    // bump and old wallets still open.
    put_u64(&mut p, wallet.start_hint.len() as u64);
    p.extend_from_slice(wallet.start_hint.as_bytes());
    // Then the "start at the tip once one is known" flag, one byte. Same
    // reasoning as the hint: a file that ends earlier is simply older.
    p.push(wallet.start_at_tip as u8);
    // Then the near-tip pass, two heights (0/0 = none). A fast region is
    // never at height 0 — one is only opened above `restore_height`.
    let (lo, done) = wallet.fast.map_or((0, 0), |f| (f.lo, f.done));
    put_u64(&mut p, lo);
    put_u64(&mut p, done);
    // Then how many subaddresses, and how many accounts, the scan
    // covered. Files written before these fields end after the fast
    // pass; open() reads the missing field as zero and rewinds once.
    put_u64(&mut p, u64::from(wallet.subaddress_lookahead));
    put_u64(&mut p, u64::from(wallet.subaddress_accounts));
    // Then one block time per history entry, same order. A file written
    // before this section just ends earlier, and the reader leaves those
    // entries at 0 ("time unknown") rather than inventing 1970.
    put_u64(&mut p, wallet.history.len() as u64);
    for h in &wallet.history {
        put_u64(&mut p, h.time);
    }
    // Then the next subaddress to hand out. Same rule again: a file that
    // ends at the block times is simply older, and opens with none issued.
    put_u64(&mut p, u64::from(wallet.subaddress_cursor));
    // Then what a sent transaction cost and what it was, one row per
    // history entry in the same order. A file that ends at the cursor has
    // neither, which is exactly what incoming payments have anyway.
    put_u64(&mut p, wallet.history.len() as u64);
    for h in &wallet.history {
        put_u64(&mut p, h.fee.unwrap_or(0));
        let raw = h.hex.as_deref().unwrap_or("");
        put_u64(&mut p, raw.len() as u64);
        p.extend_from_slice(raw.as_bytes());
    }
    // Then the notes, keyed by transaction hash rather than by position.
    // A note belongs to the payment it describes, and a history rebuilt
    // from the chain must not hand it to whatever now sits at that index.
    // Only entries that have one are written, so an unannotated wallet
    // pays nothing for the feature.
    let notes: Vec<&HistoryEntry> = wallet.history.iter().filter(|h| h.note.is_some()).collect();
    put_u64(&mut p, notes.len() as u64);
    for h in notes {
        p.extend_from_slice(&h.tx_hash);
        let note = h.note.as_deref().unwrap_or("");
        put_u64(&mut p, note.len() as u64);
        p.extend_from_slice(note.as_bytes());
    }
    // Then the subaddress names, keyed by index. Sorted, because a
    // HashMap's order changes between runs and a wallet file that
    // rewrites itself into a different order every save is not
    // diffable or reproducible. A file that ends at the notes is simply
    // older and opens unlabelled.
    let mut labels: Vec<(u32, u32, &String)> =
        wallet.labels.iter().map(|(&(a, m), n)| (a, m, n)).collect();
    labels.sort_by_key(|&(a, m, _)| (a, m));
    put_u64(&mut p, labels.len() as u64);
    for (account, minor, name) in labels {
        put_u64(&mut p, u64::from(account));
        put_u64(&mut p, u64::from(minor));
        put_u64(&mut p, name.len() as u64);
        p.extend_from_slice(name.as_bytes());
    }
    // Then the frozen key images, sorted for the same reproducible-file
    // reason as the names. A file that ends at the names is simply older
    // and opens with nothing frozen.
    let mut frozen: Vec<[u8; 32]> = wallet.frozen.iter().copied().collect();
    frozen.sort_unstable();
    put_u64(&mut p, frozen.len() as u64);
    for key_image in frozen {
        p.extend_from_slice(&key_image);
    }
    // Then the coin names, keyed by key image and sorted for the same
    // reproducible-file reason. A file that ends at the frozen set is
    // simply older and opens with every coin unnamed.
    let mut coin_names: Vec<([u8; 32], &String)> = wallet
        .output_labels
        .iter()
        .map(|(&key_image, name)| (key_image, name))
        .collect();
    coin_names.sort_by_key(|&(key_image, _)| key_image);
    put_u64(&mut p, coin_names.len() as u64);
    for (key_image, name) in coin_names {
        p.extend_from_slice(&key_image);
        put_u64(&mut p, name.len() as u64);
        p.extend_from_slice(name.as_bytes());
    }
    // Then the proof keys, keyed by txid and sorted for the same
    // reproducible-file reason. A file that ends at the coin names is
    // simply older and opens with no proofs to offer.
    let mut tx_keys: Vec<([u8; 32], [u8; 32])> = wallet
        .tx_keys
        .iter()
        .map(|(&txid, &key)| (txid, key))
        .collect();
    tx_keys.sort_by_key(|&(txid, _)| txid);
    put_u64(&mut p, tx_keys.len() as u64);
    for (txid, mut key) in tx_keys {
        p.extend_from_slice(&txid);
        p.extend_from_slice(&key);
        key.zeroize();
    }
    // Deleted account indices, sorted for reproducible files. Older files
    // end at tx_keys and open with no deleted accounts.
    let mut deleted_accounts: Vec<u32> = wallet.deleted_accounts.iter().copied().collect();
    deleted_accounts.sort_unstable();
    put_u64(&mut p, deleted_accounts.len() as u64);
    for acct in deleted_accounts {
        put_u64(&mut p, u64::from(acct));
    }
    // Encrypted swap history, newest first, capped at MAX_SAVED_ORDERS.
    // Older files end at deleted_accounts and open with an empty history.
    let swap_count = wallet.swap_history.len().min(crate::swap::MAX_SAVED_ORDERS);
    put_u64(&mut p, swap_count as u64);
    for o in wallet.swap_history.iter().take(swap_count) {
        put_u64(&mut p, o.created_at);
        p.push(match o.rail {
            crate::swap::Rail::CypherGoat => 0,
            crate::swap::Rail::GhostSwap => 1,
        });
        p.push(match o.rate_mode {
            crate::swap::RateMode::Floating => 0,
            crate::swap::RateMode::Fixed => 1,
        });
        for field in [
            o.trade_id.as_str(),
            o.status.as_str(),
            o.ticker_from.as_str(),
            o.ticker_to.as_str(),
        ] {
            put_u64(&mut p, field.len() as u64);
            p.extend_from_slice(field.as_bytes());
        }
        put_u64(&mut p, o.amount_from.to_bits());
        put_u64(&mut p, o.amount_to.to_bits());
    }

    let mut rng = OsRng;
    let mut nonce = [0u8; 12];
    use rand_core::RngCore as _;
    rng.fill_bytes(&mut nonce);
    let (m_cost, t_cost, p_cost) = default_kdf_params();
    let cached = wallet.cached_kdf.lock().ok().and_then(|g| {
        g.as_ref()
            .filter(|c| {
                c.password.as_str() == wallet.password.as_str()
                    && c.m_cost == m_cost
                    && c.t_cost == t_cost
                    && c.p_cost == p_cost
            })
            .map(|c| (c.salt, Zeroizing::new(*c.key)))
    });
    let (salt, key) = match cached {
        Some(pair) => pair,
        None => {
            let mut salt = [0u8; 16];
            rng.fill_bytes(&mut salt);
            let mut raw_key = argon_key(&wallet.password, &salt, m_cost, t_cost, p_cost)?;
            let key = Zeroizing::new(raw_key);
            raw_key.zeroize();
            crate::munlock_slice(&raw_key);
            if let Ok(mut g) = wallet.cached_kdf.lock() {
                *g = Some(CachedKdfKey {
                    password: wallet.password.clone(),
                    salt,
                    m_cost,
                    t_cost,
                    p_cost,
                    key: key.clone(),
                });
            }
            (salt, key)
        }
    };
    let mut header = Vec::with_capacity(HEADER_LEN);
    header.extend_from_slice(MAGIC);
    header.extend_from_slice(&m_cost.to_le_bytes());
    header.extend_from_slice(&t_cost.to_le_bytes());
    header.extend_from_slice(&p_cost.to_le_bytes());
    header.extend_from_slice(&salt);
    header.extend_from_slice(&nonce);

    let ct = ChaCha20Poly1305::new_from_slice(&*key)
        .map_err(|e| format!("cipher: {e}"))?
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: p.as_slice(),
                aad: &header,
            },
        )
        .map_err(|e| format!("encrypt: {e}"))?;
    drop(key);
    drop(p);

    let mut file = header;
    file.extend_from_slice(&ct);
    if let Some(parent) = wallet.file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir: {e}"))?;
    }
    let mut suffix = [0u8; 8];
    rng.fill_bytes(&mut suffix);
    let mut tmp_name = wallet.file.as_os_str().to_os_string();
    tmp_name.push(format!(
        ".tmp.{}.{}",
        std::process::id(),
        hex::encode(suffix)
    ));
    let tmp = PathBuf::from(tmp_name);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let write_res: Result<(), String> = (|| {
        use std::io::Write as _;
        let mut f = opts.open(&tmp).map_err(|e| format!("write: {e}"))?;
        f.write_all(&file).map_err(|e| format!("write: {e}"))?;
        f.sync_all().map_err(|e| format!("sync: {e}"))?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, &wallet.file) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("rename: {e}"));
    }
    #[cfg(unix)]
    if let Some(parent) = wallet.file.parent() {
        std::fs::File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(|e| format!("directory sync: {e}"))?;
    }
    chmod_600(&wallet.file);
    Ok(())
}

/// Decrypt a wallet file into its plaintext body.
///
/// Shared by [`open`] and [`change_password`]: both need to know whether
/// a password opens the file, and the magic/salt/nonce handling should
/// only be written once.
fn decrypt_file(path: &Path, password: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    decrypt_file_with_kdf(path, password).map(|(pt, _)| pt)
}

fn decrypt_file_with_kdf(
    path: &Path,
    password: &str,
) -> Result<(Zeroizing<Vec<u8>>, CachedKdfKey), String> {
    let raw = std::fs::read(path).map_err(|e| format!("read: {e}"))?;
    if raw.len() < HEADER_LEN || &raw[..8] != MAGIC {
        return Err("not an xmrtui wallet file".to_string());
    }
    let m_cost = u32::from_le_bytes(raw[8..12].try_into().expect("4 bytes"));
    let t_cost = u32::from_le_bytes(raw[12..16].try_into().expect("4 bytes"));
    let p_cost = u32::from_le_bytes(raw[16..20].try_into().expect("4 bytes"));
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    salt.copy_from_slice(&raw[20..36]);
    nonce.copy_from_slice(&raw[36..48]);
    let header = &raw[..HEADER_LEN];
    let mut raw_key = argon_key(password, &salt, m_cost, t_cost, p_cost)?;
    let pt = ChaCha20Poly1305::new_from_slice(&raw_key)
        .map_err(|e| format!("cipher: {e}"))?
        .decrypt(
            &Nonce::from(nonce),
            Payload {
                msg: &raw[HEADER_LEN..],
                aad: header,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| "wrong password or corrupt file".to_string());
    let cached = CachedKdfKey {
        password: Zeroizing::new(password.to_string()),
        salt,
        m_cost,
        t_cost,
        p_cost,
        key: Zeroizing::new(raw_key),
    };
    raw_key.zeroize();
    crate::munlock_slice(&raw_key);
    pt.map(|pt| (pt, cached))
}

/// Whether `password` is the one this wallet's file is encrypted with.
///
/// Answered by decrypting the file, not by comparing with the copy held in
/// memory: the file is what a backup has to be opened with, and a handle
/// that outlived a re-encryption elsewhere should not vouch for a password
/// the file no longer accepts.
pub fn check_password_path(file: &Path, password: &str) -> Result<(), String> {
    decrypt_file(file, password).map(|_| ())
}

pub fn check_password(wallet: &OpenWallet, password: &str) -> Result<(), String> {
    check_password_path(&wallet.file, password)
}

/// Re-encrypt the wallet file under a new password.
///
/// The current password is checked by decrypting the file, not by
/// comparing it with the copy held in memory: the file is what is being
/// rewritten, and a typo has to fail before the only copy of the keys is
/// touched. A failed save puts the old password back, so the handle and
/// the file still agree.
pub fn change_password(wallet: &mut OpenWallet, current: &str, new: &str) -> Result<(), String> {
    if wallet.file.as_os_str().is_empty() {
        return Err("no wallet file set".to_string());
    }
    if new.is_empty() {
        return Err("the new password cannot be empty".to_string());
    }
    decrypt_file(&wallet.file, current)?;
    let old = std::mem::replace(&mut wallet.password, Zeroizing::new(new.to_string()));
    let old_kdf = wallet.cached_kdf.lock().ok().and_then(|mut g| g.take());
    match save(wallet) {
        Ok(()) => Ok(()),
        Err(e) => {
            wallet.password = old;
            if let Ok(mut g) = wallet.cached_kdf.lock() {
                *g = old_kdf;
            }
            Err(e)
        }
    }
}

pub fn open(
    path: &Path,
    password: &str,
    address_check: Option<Network>,
) -> Result<OpenWallet, String> {
    let (pt, kdf) = decrypt_file_with_kdf(path, password)?;

    let mut pos = 0;
    let net_byte = *pt
        .get(pos)
        .ok_or_else(|| "wallet file truncated".to_string())?;
    let network = network_from_byte(net_byte)?;
    pos += 1;
    if let Some(want) = address_check {
        if want != network {
            return Err("wallet is for a different network".to_string());
        }
    }
    let restore_height = get_u64(&pt, &mut pos)?;
    let scanned = get_u64(&pt, &mut pos)?;
    if pos + 64 > pt.len() {
        return Err("wallet file truncated".to_string());
    }
    let mut spend_b = [0u8; 32];
    let mut view_b = [0u8; 32];
    spend_b.copy_from_slice(&pt[pos..pos + 32]);
    view_b.copy_from_slice(&pt[pos + 32..pos + 64]);
    pos += 64;
    let spend = DalekScalar::from_canonical_bytes(spend_b)
        .into_option()
        .ok_or_else(|| "corrupt spend key".to_string())?;
    let view = DalekScalar::from_canonical_bytes(view_b)
        .into_option()
        .ok_or_else(|| "corrupt view key".to_string())?;
    spend_b.zeroize();
    view_b.zeroize();
    let keys = Keys {
        spend: Zeroizing::new(spend),
        view: Zeroizing::new(view),
    };

    let n_out = get_u64(&pt, &mut pos)?;
    let mut outputs = Vec::new();
    for _ in 0..n_out {
        let len = usize::try_from(get_u64(&pt, &mut pos)?)
            .map_err(|_| "wallet file truncated".to_string())?;
        let end = pos
            .checked_add(len)
            .filter(|&e| e <= pt.len())
            .ok_or_else(|| "wallet file truncated".to_string())?;
        let output =
            WalletOutput::read(&mut &pt[pos..end]).map_err(|_| "bad output".to_string())?;
        pos = end;
        let amount = get_u64(&pt, &mut pos)?;
        let seen_height = get_u64(&pt, &mut pos)?;
        if pos + 1 + 32 > pt.len() {
            return Err("wallet file truncated".to_string());
        }
        let spent = pt[pos] != 0;
        pos += 1;
        let mut ki = [0u8; 32];
        ki.copy_from_slice(&pt[pos..pos + 32]);
        pos += 32;
        outputs.push(StoredOutput {
            output,
            amount,
            seen_height,
            spent,
            key_image: ki,
        });
    }
    let n_keys = get_u64(&pt, &mut pos)?;
    let mut seen_keys = HashSet::new();
    for _ in 0..n_keys {
        if pos + 32 > pt.len() {
            return Err("wallet file truncated".to_string());
        }
        let mut k = [0u8; 32];
        k.copy_from_slice(&pt[pos..pos + 32]);
        pos += 32;
        seen_keys.insert(k);
    }
    let n_h = get_u64(&pt, &mut pos)?;
    let mut history = Vec::new();
    for _ in 0..n_h {
        if pos + 1 + 8 + 8 + 32 > pt.len() {
            return Err("wallet file truncated".to_string());
        }
        let kind = if pt[pos] == 0 {
            EntryKind::In
        } else {
            EntryKind::Out
        };
        pos += 1;
        let height = get_u64(&pt, &mut pos)?;
        let amount = get_u64(&pt, &mut pos)?;
        let mut tx_hash = [0u8; 32];
        tx_hash.copy_from_slice(&pt[pos..pos + 32]);
        pos += 32;
        let llen = usize::try_from(get_u64(&pt, &mut pos)?)
            .map_err(|_| "wallet file truncated".to_string())?;
        let end = pos
            .checked_add(llen)
            .filter(|&e| e <= pt.len())
            .ok_or_else(|| "wallet file truncated".to_string())?;
        let label = String::from_utf8_lossy(&pt[pos..end]).into_owned();
        pos = end;
        history.push(HistoryEntry {
            kind,
            height,
            amount,
            tx_hash,
            label,
            subaddress: None, // rebuilt below from the outputs
            time: 0,          // read from the section after the history
            fee: None,        // read from the section after the cursor
            hex: None,
            note: None, // read from the section after the fees
        });
    }
    let mut start_hint = String::new();
    let mut start_at_tip = false;
    if pos < pt.len() {
        let hlen = usize::try_from(get_u64(&pt, &mut pos)?)
            .map_err(|_| "wallet file truncated".to_string())?;
        if let Some(end) = pos.checked_add(hlen).filter(|&e| e <= pt.len()) {
            start_hint = String::from_utf8_lossy(&pt[pos..end]).into_owned();
            pos = end;
            if pos < pt.len() {
                start_at_tip = pt[pos] != 0;
                pos += 1;
            }
        }
    }
    let fast = if pos + 16 <= pt.len() {
        let lo = get_u64(&pt, &mut pos)?;
        let done = get_u64(&pt, &mut pos)?;
        (lo > 0).then_some(FastScan { lo, done })
    } else {
        None
    };
    let saved_u32 = |pos: usize| -> u32 {
        if pos + 8 <= pt.len() {
            u32::try_from(u64::from_le_bytes(
                pt[pos..pos + 8].try_into().expect("8 bytes"),
            ))
            .unwrap_or(u32::MAX)
        } else {
            0
        }
    };
    let saved_lookahead = saved_u32(pos);
    let saved_accounts = saved_u32(pos + 8);
    // Block times ride after the subaddress range, one per history entry.
    // Each is optional: a short or missing section leaves the entries it
    // does not cover at 0.
    let mut at = pos + 16;
    if at + 8 <= pt.len() {
        let n = get_u64(&pt, &mut at).unwrap_or(0) as usize;
        for h in history.iter_mut().take(n) {
            if at + 8 > pt.len() {
                break;
            }
            h.time = get_u64(&pt, &mut at).unwrap_or(0);
        }
    }
    // The subaddress cursor rides after the block times; a file written
    // before it existed reads as zero, i.e. nothing handed out yet.
    let subaddress_cursor = saved_u32(at).max(1);
    // Fees and raw transactions ride after the cursor, one pair per
    // history entry. A short or missing section leaves both unknown,
    // which is how an incoming payment reads.
    let mut sent_at = at + 8;
    if sent_at + 8 <= pt.len() {
        let n = get_u64(&pt, &mut sent_at).unwrap_or(0) as usize;
        for h in history.iter_mut().take(n) {
            if sent_at + 8 > pt.len() {
                break;
            }
            let fee = get_u64(&pt, &mut sent_at).unwrap_or(0);
            if fee > 0 {
                h.fee = Some(fee);
            }
            let Ok(len) = usize::try_from(get_u64(&pt, &mut sent_at).unwrap_or(0)) else {
                break;
            };
            if len == 0 {
                continue;
            }
            let Some(end) = sent_at.checked_add(len).filter(|&e| e <= pt.len()) else {
                break;
            };
            h.hex = Some(String::from_utf8_lossy(&pt[sent_at..end]).into_owned());
            sent_at = end;
        }
    }
    // Notes ride after the fees section, keyed by transaction hash. A file
    // written before them ends at the fees and simply has none; the same
    // rule every optional tail section follows.
    let mut notes_at = sent_at;
    // A notes section that runs off the end leaves `notes_at` somewhere
    // inside it, so whatever follows cannot be trusted either. Files are
    // authenticated whole, which makes this a corrupt-file case rather
    // than an old-file one — and old files end cleanly, right here.
    let mut tail_ok = true;
    if notes_at + 8 <= pt.len() {
        let n = get_u64(&pt, &mut notes_at).unwrap_or(0) as usize;
        for _ in 0..n {
            if notes_at + 32 + 8 > pt.len() {
                tail_ok = false;
                break;
            }
            let mut hash = [0u8; 32];
            hash.copy_from_slice(&pt[notes_at..notes_at + 32]);
            notes_at += 32;
            let Ok(len) = usize::try_from(get_u64(&pt, &mut notes_at).unwrap_or(0)) else {
                tail_ok = false;
                break;
            };
            let Some(end) = notes_at.checked_add(len).filter(|&e| e <= pt.len()) else {
                tail_ok = false;
                break;
            };
            let note = String::from_utf8_lossy(&pt[notes_at..end]).into_owned();
            notes_at = end;
            if let Some(h) = history.iter_mut().find(|h| h.tx_hash == hash) {
                h.note = Some(note);
            }
        }
    }
    // Names ride last, keyed by `(account, minor)`. Same rule as every
    // other tail: a file that ends before them has no names, and a name
    // whose index the scan never saw is kept anyway — the label belongs
    // to the address, not to the payment that revealed it.
    let mut labels = HashMap::with_capacity(16);
    let mut labels_at = notes_at;
    if tail_ok && labels_at + 8 <= pt.len() {
        let n = get_u64(&pt, &mut labels_at).unwrap_or(0) as usize;
        for _ in 0..n {
            if labels_at + 24 > pt.len() {
                break;
            }
            let account =
                u32::try_from(get_u64(&pt, &mut labels_at).unwrap_or(0)).unwrap_or(u32::MAX);
            let minor =
                u32::try_from(get_u64(&pt, &mut labels_at).unwrap_or(0)).unwrap_or(u32::MAX);
            let len = get_u64(&pt, &mut labels_at).unwrap_or(0) as usize;
            if labels_at + len > pt.len() {
                break;
            }
            let name = String::from_utf8_lossy(&pt[labels_at..labels_at + len]).into_owned();
            labels_at += len;
            if (account, minor) != (0, 0) && !name.trim().is_empty() {
                labels.insert((account, minor), name);
            }
        }
    }
    // Frozen key images ride last. As with every optional tail, a file
    // that ends before them opens with nothing frozen.
    let mut frozen = HashSet::new();
    let mut frozen_at = labels_at;
    if tail_ok && frozen_at + 8 <= pt.len() {
        let n = get_u64(&pt, &mut frozen_at).unwrap_or(0) as usize;
        for _ in 0..n {
            if frozen_at + 32 > pt.len() {
                break;
            }
            let mut key_image = [0u8; 32];
            key_image.copy_from_slice(&pt[frozen_at..frozen_at + 32]);
            frozen_at += 32;
            frozen.insert(key_image);
        }
    }
    // Coin names ride last: `key image, length, name`. A file that ends
    // before them opens with every coin unnamed, the same rule every
    // optional tail follows. A name whose coin the scan has not seen yet
    // is kept: it belongs to the key image, not to the current list.
    let mut output_labels = HashMap::with_capacity(16);
    let mut coin_at = frozen_at;
    if tail_ok && coin_at + 8 <= pt.len() {
        let n = get_u64(&pt, &mut coin_at).unwrap_or(0) as usize;
        for _ in 0..n {
            if coin_at + 40 > pt.len() {
                break;
            }
            let mut key_image = [0u8; 32];
            key_image.copy_from_slice(&pt[coin_at..coin_at + 32]);
            coin_at += 32;
            let len = get_u64(&pt, &mut coin_at).unwrap_or(0) as usize;
            if coin_at + len > pt.len() {
                break;
            }
            let name = String::from_utf8_lossy(&pt[coin_at..coin_at + len]).into_owned();
            coin_at += len;
            if !name.trim().is_empty() {
                output_labels.insert(key_image, name);
            }
        }
    }
    // Proof keys ride last: `txid, tx key`. Same rule again — a file that
    // ends before them opens with nothing to prove, and a key whose
    // transaction the scan has not re-found is kept anyway.
    let mut tx_keys = HashMap::with_capacity(16);
    let mut proof_at = coin_at;
    if tail_ok && proof_at + 8 <= pt.len() {
        let n = get_u64(&pt, &mut proof_at).unwrap_or(0) as usize;
        for _ in 0..n {
            if proof_at + 64 > pt.len() {
                break;
            }
            let mut txid = [0u8; 32];
            txid.copy_from_slice(&pt[proof_at..proof_at + 32]);
            let mut key = [0u8; 32];
            key.copy_from_slice(&pt[proof_at + 32..proof_at + 64]);
            proof_at += 64;
            tx_keys.insert(txid, key);
        }
    }
    let mut deleted_accounts = HashSet::new();
    let mut del_at = proof_at;
    if tail_ok && del_at + 8 <= pt.len() {
        let n = get_u64(&pt, &mut del_at).unwrap_or(0) as usize;
        for _ in 0..n {
            let Ok(acct) = get_u64(&pt, &mut del_at) else {
                break;
            };
            if let Ok(a) = u32::try_from(acct) {
                if a != 0 {
                    deleted_accounts.insert(a);
                }
            }
        }
    }

    let mut swap_history = Vec::new();
    let mut swap_at = del_at;
    if tail_ok && swap_at + 8 <= pt.len() {
        let n = get_u64(&pt, &mut swap_at).unwrap_or(0) as usize;
        let read_str = |at: &mut usize| -> Option<String> {
            let len = get_u64(&pt, at).ok()? as usize;
            let end = at.checked_add(len)?;
            if end > pt.len() {
                return None;
            }
            let s = String::from_utf8_lossy(&pt[*at..end]).into_owned();
            *at = end;
            Some(s)
        };
        for _ in 0..n {
            let Ok(created_at) = get_u64(&pt, &mut swap_at) else {
                break;
            };
            if swap_at + 2 > pt.len() {
                break;
            }
            let rail = match pt[swap_at] {
                1 => crate::swap::Rail::GhostSwap,
                _ => crate::swap::Rail::CypherGoat,
            };
            let rate_mode = match pt[swap_at + 1] {
                1 => crate::swap::RateMode::Fixed,
                _ => crate::swap::RateMode::Floating,
            };
            swap_at += 2;
            let Some(trade_id) = read_str(&mut swap_at) else {
                break;
            };
            let Some(status_s) = read_str(&mut swap_at) else {
                break;
            };
            let Some(ticker_from) = read_str(&mut swap_at) else {
                break;
            };
            let Some(ticker_to) = read_str(&mut swap_at) else {
                break;
            };
            let Ok(from_bits) = get_u64(&pt, &mut swap_at) else {
                break;
            };
            let Ok(to_bits) = get_u64(&pt, &mut swap_at) else {
                break;
            };
            if !trade_id.is_empty() {
                swap_history.push(crate::swap::SavedOrder {
                    rail,
                    rate_mode,
                    trade_id,
                    status: crate::swap::TradeStatus::parse(&status_s),
                    ticker_from,
                    ticker_to,
                    amount_from: f64::from_bits(from_bits),
                    amount_to: f64::from_bits(to_bits),
                    created_at,
                });
            }
        }
        swap_history.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        swap_history.truncate(crate::swap::MAX_SAVED_ORDERS);
    }

    if swap_at < pt.len() {
        return Err(
            "wallet file was written by a newer version of xmrtui; upgrade before opening"
                .to_string(),
        );
    }

    let mut wallet = OpenWallet::new(keys, network, restore_height);
    wallet.scanned = scanned;
    wallet.key_images = outputs
        .iter()
        .enumerate()
        .map(|(i, o)| (o.key_image, i))
        .collect();
    wallet.outputs = outputs;
    wallet.seen_keys = seen_keys;
    wallet.history = history;
    wallet.labels = labels;
    wallet.frozen = frozen;
    wallet.output_labels = output_labels;
    wallet.tx_keys = tx_keys;
    wallet.deleted_accounts = deleted_accounts;
    wallet.swap_history = swap_history;
    wallet.start_hint = start_hint;
    wallet.start_at_tip = start_at_tip;
    wallet.fast = fast;
    wallet.subaddress_cursor = subaddress_cursor;
    // A file written before subaddresses were registered, or before the
    // other accounts were, only has a cursor for part of the range.
    // Rewind to the height it was told to start from and re-read the
    // chain once; already-found outputs stay and seen_keys keeps them
    // from being recorded twice.
    let covered = saved_lookahead >= SUBADDRESS_LOOKAHEAD && saved_accounts >= SUBADDRESS_ACCOUNTS;
    if !covered && (wallet.scanned > wallet.restore_height || wallet.fast.is_some()) {
        wallet.scanned = wallet.restore_height;
        wallet.fast = None;
    }
    // Keep a range the file had grown to: a wallet with hundreds of
    // subaddresses must not shrink to the default and rewind again.
    wallet.subaddress_lookahead = saved_lookahead.max(SUBADDRESS_LOOKAHEAD);
    wallet.subaddress_accounts = saved_accounts.max(SUBADDRESS_ACCOUNTS);

    // Subaddress tags are rebuilt from the outputs rather than stored:
    // the output carries its index already, and a history row only needs
    // to point at it. Files written before the tags existed get them
    // here, without a format change.
    let tags: HashMap<[u8; 32], (u32, u32)> = wallet
        .outputs
        .iter()
        .filter_map(|o| {
            let i = o.output.subaddress()?;
            Some((o.output.transaction(), (i.account(), i.address())))
        })
        .collect();
    for h in wallet.history.iter_mut() {
        if h.kind == EntryKind::In {
            h.subaddress = tags.get(&h.tx_hash).copied();
        }
    }
    wallet.file = path.to_path_buf();
    wallet.password = Zeroizing::new(password.to_string());
    if (kdf.m_cost, kdf.t_cost, kdf.p_cost) == default_kdf_params() {
        if let Ok(mut g) = wallet.cached_kdf.lock() {
            *g = Some(kdf);
        }
    }
    Ok(wallet)
}

/// Open a wallet and hold an exclusive lock on it for as long as the
/// handle lives.
///
/// A terminal that dies (a GPU reset took Warp out on this machine) can
/// leave an invisible scanner running. Without the lock the next launch
/// writes the same wallet file from two processes and the later save
/// wins, which rolls the scan back. The lock is advisory, released by
/// the kernel when the process exits however it exits.
pub fn open_locked(
    path: &Path,
    password: &str,
    address_check: Option<Network>,
) -> Result<OpenWallet, String> {
    let lock = lock_wallet(path)?;
    let mut wallet = open(path, password, address_check)?;
    wallet.lock = Some(lock);
    Ok(wallet)
}

/// Take `<wallet>.lock`. A stale pid in the file does not matter: the
/// lock itself is what is checked, and the kernel drops it on exit.
fn lock_wallet(path: &Path) -> Result<std::fs::File, String> {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    let lock_path = PathBuf::from(name);
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir: {e}"))?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("lock {}: {e}", lock_path.display()))?;
    file.try_lock().map_err(|e| match e {
        std::fs::TryLockError::WouldBlock => {
            let pid = std::fs::read_to_string(&lock_path).unwrap_or_default();
            let pid = pid.trim();
            if pid.is_empty() {
                "wallet is open in another xmrtui process".to_string()
            } else {
                format!("wallet is open in another xmrtui process (pid {pid})")
            }
        }
        std::fs::TryLockError::Error(e) => {
            format!("lock {}: {e}", lock_path.display())
        }
    })?;
    // Best effort, for the message above on the next launch.
    let _ = std::fs::write(&lock_path, std::process::id().to_string());
    chmod_600(&lock_path);
    Ok(file)
}

// --- amount helpers -----------------------------------------------------

pub const PICO: u64 = 1_000_000_000_000;

/// Parse "1.5" XMR -> piconero. No floats.
pub fn parse_xmr(s: &str) -> Result<u64, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("empty amount".to_string());
    }
    let (whole, frac) = match s.split_once('.') {
        Some((w, f)) => (w, f),
        None => (s, ""),
    };
    if frac.len() > 12 {
        return Err("too many decimals (max 12)".to_string());
    }
    let w: u64 = if whole.is_empty() {
        0
    } else {
        whole.parse().map_err(|_| "bad amount".to_string())?
    };
    let mut f = frac.to_string();
    while f.len() < 12 {
        f.push('0');
    }
    let frac: u64 = if f.is_empty() {
        0
    } else {
        f.parse().map_err(|_| "bad amount".to_string())?
    };
    w.checked_mul(PICO)
        .and_then(|x| x.checked_add(frac))
        .ok_or_else(|| "amount overflow".to_string())
}

/// Live address check for the send pane. Deliberately the same parser
/// the broadcast path uses, so the pane can't green-light an address the
/// send would then reject (or accept a stagenet address on mainnet).
pub fn addr_valid(network: Network, s: &str) -> bool {
    MoneroAddress::from_str(network, s.trim()).is_ok()
}

pub fn format_xmr(pico: u64) -> String {
    format!("{}.{:012}", pico / PICO, pico % PICO)
}

/// Short form for display: `12.481`, never `12.481000000000`.
pub fn format_xmr_short(pico: u64) -> String {
    if pico == 0 {
        return "0".to_string();
    }
    // One allocation: build the full string once, then truncate the
    // trailing zeros (and a now-bare `.`) in place instead of copying
    // the trimmed form into a second `String`.
    let mut s = format_xmr(pico);
    let bytes = s.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == b'0' {
        end -= 1;
    }
    if end > 0 && bytes[end - 1] == b'.' {
        end -= 1;
    }
    s.truncate(end);
    s
}

/// The `monero:` URI a payer's wallet scans, with the amount baked in
/// when the request carries one: `monero:<address>?tx_amount=1.5`. The
/// suffix is XMR as a plain decimal, trimmed of trailing zeros, because a
/// scanner reads it as a number and `1.500000000000` is only noise. No
/// amount is the bare address, which is still a valid payload.
pub fn payment_uri(address: &str, amount: Option<u64>) -> String {
    match amount.filter(|p| *p > 0) {
        Some(p) => format!(
            "monero:{}?tx_amount={}",
            address.trim(),
            format_xmr_short(p)
        ),
        None => format!("monero:{}", address.trim()),
    }
}

/// RFC 4180 quoting: quote only a field that has to be quoted, and
/// double the quotes inside it. `\r` is included even though a note is
/// typed on one line — a paste can carry one, and a bare CR inside an
/// unquoted field ends a row for half the CSV readers in the world.
fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// The activity list as a file an accountant can open.
///
/// Amounts are XMR to twelve places (the chain's own precision, so a
/// reader never has to ask what a rounding step did), and the fee is
/// empty when it is unknown — an incoming payment has no fee this wallet
/// can know, and a zero would be a lie about what the sender paid. Times
/// are RFC 3339 UTC; an entry written before times were kept has an empty
/// field rather than 1970-01-01.
pub fn export_csv(wallet: &OpenWallet) -> String {
    let mut out =
        String::from("direction,amount_xmr,fee_xmr,height,time_utc,txid,subaddress,note\n");
    for h in &wallet.history {
        let dir = match h.kind {
            EntryKind::In => "in",
            EntryKind::Out => "out",
        };
        let fee = h.fee.map(format_xmr).unwrap_or_default();
        // A pending send has a broadcast time but no block; both columns
        // stay blank, because `0` would read as block zero and a date
        // would imply the transaction was mined.
        let time = if h.time == 0 || h.height == 0 {
            String::new()
        } else {
            crate::time::rfc3339(h.time)
        };
        let height = if h.height == 0 {
            String::new()
        } else {
            h.height.to_string()
        };
        let sub = h
            .subaddress
            .map(|(a, m)| format!("{a}/{m}"))
            .unwrap_or_else(|| "main".to_string());
        let note = h.note.as_deref().unwrap_or("");
        let fields = [
            dir.to_string(),
            format_xmr(h.amount),
            fee,
            height,
            time,
            hex::encode(h.tx_hash),
            sub,
            note.to_string(),
        ];
        let line: Vec<String> = fields.iter().map(|f| csv_field(f)).collect();
        out.push_str(&line.join(","));
        out.push('\n');
    }
    out
}

// ponytail: runnable checks for the money paths (amounts, seeds).
#[cfg(test)]
mod tests {
    #[test]
    fn a_reset_is_a_rejected_bulk_download_a_bad_hash_is_not() {
        assert!(super::bulk_rejected("connection reset by peer"));
        assert!(super::bulk_rejected("timeout reached"));
        assert!(!super::bulk_rejected(
            "block 12: transaction aa is not bb at its position"
        ));
    }

    use super::*;

    #[test]
    fn address_labels_drop_account_zero_but_keep_its_index() {
        assert_eq!(sub_label(None), "main");
        assert_eq!(sub_label(Some((0, 0))), "main");
        assert_eq!(sub_label(Some((0, 3))), "sub 3");
        // Another account needs the prefix: that is the one thing that
        // tells it apart from an account-0 address with the same index.
        assert_eq!(sub_label(Some((1, 3))), "1/3");
    }

    #[test]
    fn a_send_source_names_one_address_or_the_whole_wallet() {
        for spec in ["", "  ", "auto", "all", "ALL"] {
            let s = SendSource::parse(spec).unwrap();
            assert_eq!(s, SendSource::Aggregate);
            assert_eq!(s.label(), "all");
            assert_eq!(s.address(), None);
            assert!(s.matches_tag(None));
            assert!(s.matches_tag(Some((0, 3))));
            assert_eq!(s.change_index(), None);
        }
        for spec in ["main", "0", "0/0", "MAIN"] {
            let s = SendSource::parse(spec).unwrap();
            assert_eq!(s, SendSource::Address(0, 0));
            assert_eq!(s.label(), "main");
            assert_eq!(s.address(), Some((0, 0)));
            assert!(s.matches_tag(None));
            assert!(s.matches_tag(Some((0, 0))));
            assert!(!s.matches_tag(Some((0, 3))));
            assert_eq!(s.change_index(), None);
        }
        for spec in ["3", "sub 3", "sub   3"] {
            let s = SendSource::parse(spec).unwrap();
            assert_eq!(s, SendSource::Address(0, 3));
            assert_eq!(s.label(), "sub 3");
            assert_eq!(s.address(), Some((0, 3)));
            assert!(!s.matches_tag(None));
            assert!(!s.matches_tag(Some((0, 2))));
            assert!(s.matches_tag(Some((0, 3))));
            let index = s.change_index().expect("subaddress change");
            assert_eq!((index.account(), index.address()), (0, 3));
        }
        let account = SendSource::parse("1/12").unwrap();
        assert_eq!(account, SendSource::Address(1, 12));
        assert_eq!(account.label(), "1/12");
        assert!(account.matches_tag(Some((1, 12))));
        assert!(!account.matches_tag(Some((0, 12))));
        let index = account.change_index().expect("subaddress change");
        assert_eq!((index.account(), index.address()), (1, 12));

        for bad in ["x", "1/", "/2", "sub", "sub x", "1/2/3"] {
            assert!(SendSource::parse(bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn a_send_source_must_be_within_the_scanned_range() {
        let w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            1_000,
        );
        assert!(w.validate_send_source(SendSource::Aggregate).is_ok());
        assert!(w.validate_send_source(SendSource::Address(0, 0)).is_ok());
        assert!(w.validate_send_source(SendSource::Address(0, 1)).is_ok());
        assert!(w.validate_send_source(SendSource::Address(1, 0)).is_ok());
        let past = w
            .validate_send_source(SendSource::Address(0, SUBADDRESS_LOOKAHEAD + 1))
            .unwrap_err();
        assert!(past.contains("outside the scanned range"), "{past}");
        let account = w
            .validate_send_source(SendSource::Address(SUBADDRESS_ACCOUNTS, 1))
            .unwrap_err();
        assert!(account.contains("outside the scanned range"), "{account}");
    }

    /// Build a stored output with no chain scan: `WalletOutput` is only
    /// constructible through its serialized form, so encode the minimal
    /// valid record and read it back.
    fn test_output(
        tx: [u8; 32],
        subaddress: Option<(u32, u32)>,
        amount: u64,
        seen_height: u64,
        spent: bool,
        key_image: [u8; 32],
    ) -> StoredOutput {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&tx);
        bytes.extend_from_slice(&0u64.to_le_bytes()); // index in transaction
        bytes.extend_from_slice(&0u64.to_le_bytes()); // index on chain
                                                      // Identity point and zero scalar are canonical output data.
        bytes.extend_from_slice(&{
            let mut p = [0u8; 32];
            p[0] = 1;
            p
        });
        bytes.extend_from_slice(&[0u8; 32]);
        // Commitment mask = 1, amount = 0.
        bytes.extend_from_slice(&{
            let mut s = [0u8; 32];
            s[0] = 1;
            s
        });
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.push(0); // no extra timelock
        match subaddress {
            Some((account, minor)) => {
                bytes.push(1);
                bytes.extend_from_slice(&account.to_le_bytes());
                bytes.extend_from_slice(&minor.to_le_bytes());
            }
            None => bytes.push(0),
        }
        bytes.push(0); // no payment id
        bytes.push(0); // no arbitrary data
        let output = WalletOutput::read(&mut &bytes[..]).expect("synthetic output");
        StoredOutput {
            output,
            amount,
            seen_height,
            spent,
            key_image,
        }
    }

    #[test]
    fn a_tx_sweep_takes_only_that_transactions_spendable_coins() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000);
        let tx = [7u8; 32];
        let other = [8u8; 32];
        let ki = |n: u8| [n; 32];
        w.outputs = vec![
            // Eligible on main.
            test_output(tx, None, 1_000, 100, false, ki(1)),
            // Eligible on sub 3, and younger than the higher-sorted one.
            test_output(tx, Some((0, 3)), 2_000, 110, false, ki(2)),
            // Still inside the 10-block lock.
            test_output(tx, None, 3_000, 115, false, ki(3)),
            // Already spent.
            test_output(tx, None, 4_000, 100, true, ki(4)),
            // Frozen: stays out of every sweep.
            test_output(tx, None, 5_000, 100, false, ki(5)),
            // A different transaction.
            test_output(other, None, 6_000, 100, false, ki(6)),
        ];
        w.frozen.insert([5u8; 32]);

        let tip = 120;
        assert_eq!(sweep_tx_candidates(&w, &tx, tip), vec![0, 1]);
        assert_eq!(
            sweep_tx_candidates_from(&w, &tx, tip, SendSource::Address(0, 0)),
            vec![0]
        );
        assert_eq!(
            sweep_tx_candidates_from(&w, &tx, tip, SendSource::Address(0, 3)),
            vec![1]
        );
        assert!(sweep_tx_candidates_from(&w, &tx, tip, SendSource::Address(1, 2)).is_empty());
        assert_eq!(sweep_tx_candidates(&w, &other, tip), vec![5]);
        // An unknown txid finds nothing.
        assert!(sweep_tx_candidates(&w, &[9u8; 32], tip).is_empty());
    }

    #[test]
    fn a_named_address_keeps_its_index_in_front() {
        assert_eq!(sub_label_named(Some((0, 3)), None), "sub 3");
        assert_eq!(sub_label_named(Some((0, 3)), Some("rent")), "sub 3 rent");
        // Whitespace is not a name, and the main address takes none.
        assert_eq!(sub_label_named(Some((0, 3)), Some("  ")), "sub 3");
        assert_eq!(sub_label_named(None, Some("rent")), "main");
        assert_eq!(sub_label_named(Some((1, 3)), Some("rent")), "1/3 rent");
    }

    /// A name is written into the file and read back by index, so it
    /// survives a reopen — and a reopen is also what a rescan does to
    /// everything that is not in the file.
    #[test]
    fn a_subaddress_name_survives_a_reopen() {
        let dir = tmp_dir("labels");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("w.xmrw");
        w.password = Zeroizing::new("pw".to_string());

        // Nothing named yet: every label still renders as it did before
        // this feature existed.
        assert_eq!(w.label_of(Some((0, 1))), None);
        w.set_label(Some((0, 1)), " rent ").expect("name");
        w.set_label(Some((0, 2)), "gifts").expect("name");
        save(&w).expect("save");

        let opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.label_of(Some((0, 1))), Some("rent"));
        assert_eq!(opened.label_of(Some((0, 2))), Some("gifts"));
        assert_eq!(opened.label_of(Some((0, 3))), None);

        // Clearing removes the name from the file rather than writing an
        // empty one, so an unlabelled address costs nothing.
        let mut opened = opened;
        opened.set_label(Some((0, 2)), "").expect("clear");
        save(&opened).expect("save");
        let again = open(&opened.file, "pw", None).expect("open");
        assert_eq!(again.label_of(Some((0, 1))), Some("rent"));
        assert_eq!(again.label_of(Some((0, 2))), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_is_trimmed_and_guarded() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1);
        assert!(w.set_label(None, "home").is_err(), "main takes no name");
        assert!(w.set_label(Some((0, 0)), "home").is_err());
        assert!(w.set_label(Some((0, 1)), "two\nlines").is_err());
        assert!(w
            .set_label(Some((0, 1)), &"x".repeat(LABEL_MAX + 1))
            .is_err());
        w.set_label(Some((0, 1)), &"x".repeat(LABEL_MAX))
            .expect("at the limit is fine");
    }

    #[test]
    fn holdings_fold_by_address_biggest_first() {
        let rows = vec![
            (None, 100u64, false),
            (Some((0, 12)), 500, false),
            (Some((0, 12)), 250, false),
            (Some((1, 3)), 50, false),
            // Spent outputs are history, not holdings.
            (Some((0, 12)), 9_999, true),
        ];
        let got = fold_balances(rows.into_iter());
        assert_eq!(
            got,
            vec![
                AddressBalance {
                    subaddress: Some((0, 12)),
                    amount: 750,
                },
                AddressBalance {
                    subaddress: None,
                    amount: 100,
                },
                AddressBalance {
                    subaddress: Some((1, 3)),
                    amount: 50,
                },
            ]
        );
        // A wallet holding nothing still reports its main address, so the
        // pane has a row to show instead of an empty list.
        assert_eq!(
            fold_balances(std::iter::empty()),
            vec![AddressBalance {
                subaddress: None,
                amount: 0,
            }]
        );
    }

    #[test]
    fn money_round_trip() {
        assert_eq!(parse_xmr("1.5").unwrap(), 1_500_000_000_000);
        assert_eq!(parse_xmr("0.000000000001").unwrap(), 1);
        assert_eq!(format_xmr(1_500_000_000_000), "1.500000000000");
        assert!(parse_xmr("1.0000000000001").is_err());
        assert!(parse_xmr("abc").is_err());
        assert_eq!(format_xmr_short(1_500_000_000_000), "1.5");
        assert_eq!(format_xmr_short(1), "0.000000000001");
        assert_eq!(format_xmr_short(0), "0");
    }

    /// A request QR is the address plus the amount a scanner should fill
    /// in. The suffix follows the same trimmed decimal the screen shows,
    /// so a request for 1.5 does not scan as `1.500000000000`, and no
    /// amount is still a payload worth encoding.
    #[test]
    fn a_payment_uri_carries_the_amount_it_asks_for() {
        let addr = "42zWsfoYWfh2Fsd5td3WM6g7xJL8xrdiAhhHK6YMxv373gh4z3w936r3cABACqN5ctVyMHWGwv6sagoBjqie3KB386epyCY";
        assert_eq!(payment_uri(addr, None), format!("monero:{addr}"));
        assert_eq!(
            payment_uri(addr, Some(1_500_000_000_000)),
            format!("monero:{addr}?tx_amount=1.5")
        );
        // Zero is no request at all, not `tx_amount=0`.
        assert_eq!(payment_uri(addr, Some(0)), format!("monero:{addr}"));
        // The smallest unit survives the trim, so a dust request is not
        // rounded away into `0`.
        assert!(payment_uri(addr, Some(1)).ends_with("?tx_amount=0.000000000001"));
    }

    /// wallet2-compatible vector from monero-seed's own test suite
    /// (English, 25 words including the checksum).
    const VECTOR_WORDS: &str = "washing thirsty occur lectures tuesday fainted toxic adapt \
        abnormal memoir nylon mostly building shrugged online ember northern \
        ruby woes dauntless boil family illness inroads northern";
    const VECTOR_SPEND: &str = "c0af65c0dd837e666b9d0dfed62745f4df35aed7ea619b2798a709f0fe545403";
    const VECTOR_VIEW: &str = "513ba91c538a5a9069e0094de90e927c0cd147fa10428ce3ac1afd49f63e3b01";
    /// Independently derived from the keys above (ed25519 + Keccak +
    /// Monero base58), so a drift in derivation or address encoding fails
    /// here instead of producing a wallet nobody can send to.
    const VECTOR_ADDRESS: &str =
        "42zWsfoYWfh2Fsd5td3WM6g7xJL8xrdiAhhHK6YMxv373gh4z3w936r3cABACqN5ctVyMHWGwv6sagoBjqie3KB386epyCY";

    #[test]
    fn mnemonic_vector_matches_wallet2() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        assert_eq!(hex::encode(keys.spend.to_bytes()), VECTOR_SPEND);
        assert_eq!(hex::encode(keys.view.to_bytes()), VECTOR_VIEW);
        assert_eq!(keys.main_address(Network::Mainnet), VECTOR_ADDRESS);
    }

    /// The same words with a seed offset, produced by monero-wallet-cli
    /// 0.18.5.4 (`restore_deterministic_wallet` with `seed_offset`), so
    /// the offset arithmetic is checked against wallet2 itself rather
    /// than against our own idea of it.
    const OFFSET_WORDS: &str = "hunter2";
    #[cfg(feature = "seed-passphrase")]
    const OFFSET_SPEND: &str = "67379a3f6347e36520ec39c364f32b333cad33708e57495f042a3099b080400f";
    #[cfg(feature = "seed-passphrase")]
    const OFFSET_VIEW: &str = "252ec62085981c3da5294884021bf7a499aaa20c80d7d83e466dd7ed3e596a06";
    #[cfg(feature = "seed-passphrase")]
    const OFFSET_ADDRESS: &str =
        "41wEN2fCE4HLhknjL2hKi9VbpMUDEt6WuR3J5u4Q5nkfKTnomJ7yFjtBafP4Xkh1xyTN1KBGgGb5xebGgKWyDkRFFduvzGA";

    #[cfg(feature = "seed-passphrase")]
    #[test]
    fn seed_passphrase_matches_wallet2() {
        let keys = Keys::from_seed_words_with_passphrase(VECTOR_WORDS, OFFSET_WORDS).unwrap();
        assert_eq!(hex::encode(keys.spend.to_bytes()), OFFSET_SPEND);
        assert_eq!(hex::encode(keys.view.to_bytes()), OFFSET_VIEW);
        assert_eq!(keys.main_address(Network::Mainnet), OFFSET_ADDRESS);
        // Same words, no passphrase: a different wallet, not an error.
        let plain = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        assert_eq!(plain.main_address(Network::Mainnet), VECTOR_ADDRESS);
        assert_ne!(plain.spend.to_bytes(), keys.spend.to_bytes());
    }

    #[cfg(feature = "seed-passphrase")]
    #[test]
    fn passphrased_wallet_restores_from_the_words_it_printed() {
        let (keys, words) = Keys::generate_mnemonic_with_passphrase("correct horse").unwrap();
        assert_eq!(words.split_whitespace().count(), 25);
        let restored = Keys::from_seed_words_with_passphrase(&words, "correct horse").unwrap();
        assert_eq!(restored.spend.to_bytes(), keys.spend.to_bytes());
        assert_eq!(
            restored.main_address(Network::Mainnet),
            keys.main_address(Network::Mainnet)
        );
        // A typo in the passphrase is a different wallet, which is why the
        // backup screen has to say the passphrase is part of the backup.
        let typo = Keys::from_seed_words_with_passphrase(&words, "correct hors").unwrap();
        assert_ne!(typo.spend.to_bytes(), keys.spend.to_bytes());
    }

    #[cfg(not(feature = "seed-passphrase"))]
    #[test]
    fn a_seed_passphrase_is_refused_not_ignored() {
        let e = match Keys::from_seed_words_with_passphrase(VECTOR_WORDS, OFFSET_WORDS) {
            Ok(_) => panic!("a build without CryptoNight must not accept a passphrase"),
            Err(e) => e,
        };
        assert!(e.contains("seed-passphrase"), "{e}");
        let e = match Keys::generate_mnemonic_with_passphrase(OFFSET_WORDS) {
            Ok(_) => panic!("a build without CryptoNight must not accept a passphrase"),
            Err(e) => e,
        };
        assert!(e.contains("seed-passphrase"), "{e}");
    }

    #[test]
    fn restore_without_checksum_word_matches_full_seed() {
        let words: Vec<&str> = VECTOR_WORDS.split_whitespace().collect();
        let full = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let short = Keys::from_seed_words(&words[..24].join(" ")).unwrap();
        assert_eq!(full.spend.to_bytes(), short.spend.to_bytes());
        assert_eq!(full.view.to_bytes(), short.view.to_bytes());
        assert_eq!(
            short.main_address(Network::Mainnet),
            VECTOR_ADDRESS,
            "dropping the checksum word must not change the wallet"
        );
    }

    #[test]
    fn restore_accepts_pasted_formatting() {
        // A seed copied out of a chat window comes wrapped, up-cased, or
        // with stray zero-width characters. All are the same wallet.
        let words: Vec<&str> = VECTOR_WORDS.split_whitespace().collect();
        let wrapped = words
            .chunks(6)
            .map(|line| line.join("  "))
            .collect::<Vec<_>>()
            .join("\n\t");
        let upcased = wrapped.to_uppercase();
        let dirty = format!("\u{feff} {} \u{200b}", wrapped.replace(' ', " \u{200b}"));
        for input in [wrapped, upcased, dirty] {
            let keys = Keys::from_seed_words(&input).unwrap();
            assert_eq!(keys.main_address(Network::Mainnet), VECTOR_ADDRESS);
        }
    }

    /// One non-English vector per script shape: German words are
    /// capitalised (lowercasing must not be required) and Chinese has no
    /// ASCII at all. Both come from monero-seed's wallet2 vectors.
    #[test]
    fn restore_non_english_seeds() {
        let german = "Kaliber Gabelung Tapir Liveband Favorit Specht Enklave Nabel \
            Jupiter Foliant Chronik nisten löten Vase Aussage Rekord \
            Yeti Gesetz Eleganz Alraune Künstler Almweide Jahr Kastanie Almweide";
        let chinese = "摇 曲 艺 武 滴 然 效 似 赏 式 祥 歌 买 疑 小 碧 堆 博 键 房 鲜 悲 付 喷 武";
        for (words, spend, view) in [
            (
                german,
                "79801b7a1b9796856e2397d862a113862e1fdc289a205e79d8d70995b276db06",
                "99f0ec556643bd9c038a4ed86edcb9c6c16032c4622ed2e000299d527a792701",
            ),
            (
                chinese,
                "a5e4fff1706ef9212993a69f246f5c95ad6d84371692d63e9bb0ea112a58340d",
                "1176c43ce541477ea2f3ef0b49b25112b084e26b8a843e1304ac4677b74cdf02",
            ),
        ] {
            let keys = Keys::from_seed_words(words).unwrap();
            assert_eq!(hex::encode(keys.spend.to_bytes()), spend);
            assert_eq!(hex::encode(keys.view.to_bytes()), view);
        }
    }

    #[test]
    fn mnemonic_round_trip_25_words() {
        let (keys, words) = Keys::generate_mnemonic();
        assert_eq!(words.split_whitespace().count(), 25);
        let again = Keys::from_seed_words(&words).unwrap();
        assert_eq!(keys.spend.to_bytes(), again.spend.to_bytes());
        assert_eq!(keys.view.to_bytes(), again.view.to_bytes());
    }

    /// `/seed` writes the words again from the keys, so they have to be
    /// the same words and they have to restore the same wallet.
    #[test]
    fn the_keys_write_their_seed_again() {
        let (keys, words) = Keys::generate_mnemonic();
        let again = keys.mnemonic().expect("plain keys have a seed form");
        assert_eq!(*again, *words, "the same keys produce the same words");
        let restored = Keys::from_seed_words(&again).unwrap();
        assert_eq!(restored.spend.to_bytes(), keys.spend.to_bytes());
        // A vector seed reads back word for word too, not just one this
        // program minted.
        let vector = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        assert_eq!(*vector.mnemonic().unwrap(), VECTOR_WORDS.to_string());
    }

    /// The words shown for a passphrase wallet restore it on their own,
    /// which is a different — and valid — backup than the phrase written
    /// down at creation; that one needs the passphrase back.
    #[cfg(feature = "seed-passphrase")]
    #[test]
    fn the_redrawn_seed_needs_no_passphrase() {
        let (keys, _) = Keys::generate_mnemonic_with_passphrase(OFFSET_WORDS).unwrap();
        let words = keys.mnemonic().unwrap();
        let restored = Keys::from_seed_words(&words).unwrap();
        assert_eq!(restored.spend.to_bytes(), keys.spend.to_bytes());
    }

    #[test]
    fn seed_wrong_word_count_rejected_without_panic() {
        // A truncated paste must be an Err, not a panic: monero-seed's
        // parser panics on anything but 24/25 words.
        let words: Vec<&str> = VECTOR_WORDS.split_whitespace().collect();
        assert_eq!(words.len(), 25);
        // 24 words (checksum word dropped) still parses — the checksum
        // is only checked when present.
        assert!(Keys::from_seed_words(&words[..24].join(" ")).is_ok());
        assert!(Keys::from_seed_words(&words[..23].join(" ")).is_err());
        assert!(Keys::from_seed_words(&format!("{} extra", VECTOR_WORDS)).is_err());
        assert!(Keys::from_seed_words("").is_err());
        assert!(Keys::from_seed_words("not a seed at all").is_err());
    }

    /// A freeze is a promise about a coin, so it is kept by key image
    /// rather than by position and has to outlive a save/reopen: a rescan
    /// may renumber the outputs, but not the coin.
    #[test]
    fn frozen_key_images_survive_a_reopen() {
        let dir = tmp_dir("frozen");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("f.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        let coin = [0xAA; 32];
        assert!(w.set_frozen(coin, true), "freezing changes the state");
        assert!(!w.set_frozen(coin, true), "freezing twice does not");
        assert!(w.is_frozen(&coin));
        save(&w).expect("save");

        let mut opened = open(&w.file, "pw", None).expect("open");
        assert!(opened.is_frozen(&coin));
        assert!(!opened.is_frozen(&[0xBB; 32]));
        assert!(opened.set_frozen(coin, false), "thawing changes it back");
        save(&opened).expect("save thawed");
        let opened = open(&w.file, "pw", None).expect("open thawed");
        assert!(!opened.is_frozen(&coin), "a thaw survives the file too");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A coin's name follows the coin, not the row it sat in: keyed by
    /// key image like a freeze, it survives a save and a rescan that
    /// renumbers the list.
    #[test]
    fn coin_names_survive_a_reopen_and_clear_cleanly() {
        let dir = tmp_dir("coin-names");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("c.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        let coin = [0xAA; 32];
        assert_eq!(w.output_label(&coin), None);
        w.set_output_label(coin, "  rent  ").expect("name");
        assert_eq!(w.output_label(&coin), Some("rent"), "trimmed");
        w.set_output_label([0xBB; 32], "savings").expect("name");
        save(&w).expect("save");

        let mut opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.output_label(&coin), Some("rent"));
        assert_eq!(opened.output_label(&[0xBB; 32]), Some("savings"));
        assert_eq!(opened.output_label(&[0xCC; 32]), None);
        assert!(opened.set_output_label(coin, "line\nbreak").is_err());
        assert!(opened
            .set_output_label(coin, &"x".repeat(LABEL_MAX + 1))
            .is_err());
        opened.set_output_label(coin, "").expect("clear");
        save(&opened).expect("save cleared");
        let opened = open(&w.file, "pw", None).expect("open cleared");
        assert_eq!(
            opened.output_label(&coin),
            None,
            "a clear survives the file"
        );
        assert_eq!(
            opened.output_label(&[0xBB; 32]),
            Some("savings"),
            "clearing one coin leaves the others named"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A proof is only useful after a restart, when the payment is old and
    /// the sender needs to prove it: the key has to be in the file, not
    /// only in memory.
    #[test]
    fn tx_keys_survive_a_reopen() {
        let dir = tmp_dir("tx-keys");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("t.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        let txid = [0x11; 32];
        w.tx_keys.insert(txid, [0x22; 32]);
        save(&w).expect("save");

        let opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.tx_keys.get(&txid), Some(&[0x22; 32]));
        assert_eq!(
            opened.tx_key_hex(&txid).as_deref(),
            Some(&"22".repeat(32)[..])
        );
        assert_eq!(opened.tx_key_hex(&[0x33; 32]), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A tx key proves one address's outputs and nothing else. The
    /// amount comes out of the encrypted amount and is only accepted if
    /// the chain's commitment opens to it, so a wrong key cannot invent
    /// a payment.
    #[test]
    fn a_tx_key_opens_only_the_outputs_of_its_address() {
        use curve25519_dalek::constants::ED25519_BASEPOINT_POINT;
        use monero_oxide::transaction::{Output, Timelock};

        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let address = OpenWallet::new(keys, Network::Stagenet, 0).address();
        let address = MoneroAddress::from_str(Network::Stagenet, &address).unwrap();
        let tx_key = Scalar::from(curve25519_dalek::Scalar::from_bytes_mod_order([0x11; 32]));
        let amount = 1_234_567_890_123u64;

        let ecdh = address.view().into() * tx_key.into();
        let shared = tx_shared_key(&ecdh, 0, None);
        let shared_bytes = <[u8; 32]>::from(shared);
        let mut mask_preimage = b"commitment_mask".to_vec();
        mask_preimage.extend_from_slice(&shared_bytes);
        let mask = Scalar::from(curve25519_dalek::Scalar::from_bytes_mod_order(keccak256(
            mask_preimage,
        )));
        let commitment = Commitment::new(mask, amount);
        let spend: curve25519_dalek::EdwardsPoint = address.spend().into();
        let shared_scalar: curve25519_dalek::Scalar = shared.into();
        let output_key = ED25519_BASEPOINT_POINT * shared_scalar + spend;
        let output_key =
            monero_oxide::ed25519::CompressedPoint::from(output_key.compress().to_bytes());

        let mut amount_preimage = b"amount".to_vec();
        amount_preimage.extend_from_slice(&shared_bytes);
        let amount_mask = keccak256(amount_preimage);
        let encrypted = amount ^ u64::from_le_bytes(amount_mask[..8].try_into().unwrap());
        let prefix = TransactionPrefix {
            additional_timelock: Timelock::None,
            inputs: vec![Input::Gen(7)],
            outputs: vec![Output {
                amount: None,
                key: output_key,
                view_tag: None,
            }],
            extra: vec![],
        };
        let base = RctBase {
            fee: 0,
            pseudo_outs: vec![],
            encrypted_amounts: vec![EncryptedAmount::Compact {
                amount: encrypted.to_le_bytes(),
            }],
            commitments: vec![commitment.commit().compress()],
        };
        assert_eq!(
            check_tx_outputs(&prefix, Some(&base), &address, tx_key),
            (amount, 1)
        );

        let wrong = Scalar::from(curve25519_dalek::Scalar::from_bytes_mod_order([0x22; 32]));
        assert_eq!(
            check_tx_outputs(&prefix, Some(&base), &address, wrong),
            (0, 0)
        );
    }

    /// A picked set is exact: an empty pick and a key image this wallet
    /// does not hold are refused instead of quietly falling back to
    /// automatic selection.
    #[test]
    fn a_picked_output_must_be_one_this_wallet_holds() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        assert!(picked_indexes(&w, &[], 1_000_100)
            .unwrap_err()
            .contains("no outputs picked"));
        assert!(picked_indexes(&w, &[[1; 32]], 1_000_100)
            .unwrap_err()
            .contains("not in this wallet"));
    }

    #[test]
    fn restore_save_open_roundtrip() {
        // The full restore path minus the daemon: seed -> keys -> wallet
        // at height H -> encrypted file -> open -> same address, same
        // scan position.
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "xmrtui-restore-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("w.xmrw");
        w.password = Zeroizing::new("restore-pw".to_string());
        let addr = w.address();
        save(&w).expect("save restored wallet");
        let opened = open(&w.file, "restore-pw", Some(Network::Stagenet)).expect("open");
        assert_eq!(opened.address(), addr);
        assert_eq!(opened.restore_height, 1_000_000);
        assert_eq!(opened.scanned, 1_000_000);
        assert!(open(&w.file, "wrong-pw", None).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Changing the password rewrites the only copy of the keys, so the
    /// current one has to be proved before anything is written, and the
    /// old password has to stop working afterwards.
    #[test]
    fn the_password_changes_and_the_old_one_stops_working() {
        let dir = tmp_dir("pwchange");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("w.xmrw");
        w.password = Zeroizing::new("old-pw".to_string());
        let addr = w.address();
        save(&w).expect("save");

        // A wrong current password writes nothing at all.
        let err = change_password(&mut w, "wrong-pw", "new-pw").expect_err("wrong current");
        assert_eq!(err, "wrong password or corrupt file");
        assert!(open(&w.file, "old-pw", None).is_ok(), "file untouched");

        // An empty new password is refused for the same reason: the file
        // is not written, so the old one still opens it.
        assert!(change_password(&mut w, "old-pw", "").is_err());
        assert!(open(&w.file, "old-pw", None).is_ok());

        change_password(&mut w, "old-pw", "new-pw").expect("change");
        assert!(open(&w.file, "old-pw", None).is_err(), "old stops working");
        let opened = open(&w.file, "new-pw", None).expect("new works");
        assert_eq!(opened.address(), addr, "same wallet, new password");
        assert_eq!(opened.scanned, 1_000_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A cursor moved by a build that only scanned the main address must
    /// be re-read once subaddresses are registered, or payments to them
    /// stay invisible behind a "synced" label.
    #[test]
    fn a_main_address_only_cursor_rewinds_for_subaddresses() {
        let dir = tmp_dir("subaddr");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.scanned = 1_200_000;
        // What a file written before either field existed implies.
        w.subaddress_lookahead = 0;
        w.subaddress_accounts = 0;
        w.file = dir.join("old.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        save(&w).expect("save");

        let opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.restore_height, 1_000_000);
        assert_eq!(opened.scanned, 1_000_000, "rewinds to the restore height");
        assert_eq!(opened.fast, None);
        assert_eq!(opened.subaddress_lookahead, SUBADDRESS_LOOKAHEAD);
        assert_eq!(opened.subaddress_accounts, SUBADDRESS_ACCOUNTS);

        // A file from the build that scanned account 0 only: 200 minors
        // were covered, but another account's funds were still invisible.
        w.scanned = 1_200_000;
        w.subaddress_lookahead = SUBADDRESS_LOOKAHEAD;
        w.subaddress_accounts = 0;
        save(&w).expect("save");
        let opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.scanned, 1_000_000, "rewinds for the accounts");

        // A file that already covered the whole range keeps its cursor.
        w.scanned = 1_200_000;
        w.subaddress_accounts = SUBADDRESS_ACCOUNTS;
        save(&w).expect("save");
        let opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.scanned, 1_200_000);
        assert_eq!(opened.subaddress_lookahead, SUBADDRESS_LOOKAHEAD);
        assert_eq!(opened.subaddress_accounts, SUBADDRESS_ACCOUNTS);

        // A range grown past the defaults survives the round trip instead
        // of shrinking back and rewinding on every open.
        w.subaddress_lookahead = 400;
        w.subaddress_accounts = 100;
        save(&w).expect("save");
        let opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.scanned, 1_200_000);
        assert_eq!(opened.subaddress_lookahead, 400);
        assert_eq!(opened.subaddress_accounts, 100);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Addresses handed out must be distinct, derivable, and still the
    /// same after a restart: a payer told `0/2` pays an address that has
    /// to exist forever, and the next payer must not get it again.
    #[test]
    fn subaddresses_are_handed_out_in_order_and_remembered() {
        let dir = tmp_dir("issue");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("s.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        assert_eq!(w.issued_subaddresses(), 0);
        assert_eq!(w.last_subaddress(), None, "nothing to offer yet");

        let first = w.new_subaddress();
        assert_eq!(first, (0, 1), "(0, 0) is the main address");
        assert_eq!(w.new_subaddress(), (0, 2));
        let third = w.new_subaddress();
        assert_eq!(third, (0, 3));
        let addr = w.address_for(Some(third)).expect("derivable");
        assert_ne!(addr, w.address(), "a subaddress is not the main one");
        assert_eq!(w.issued_subaddresses(), 3);
        assert_eq!(w.last_subaddress(), Some(third));

        save(&w).expect("save");
        let mut opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.issued_subaddresses(), 3, "the count survives");
        assert_eq!(opened.address_for(Some(third)).unwrap(), addr);
        assert_eq!(opened.new_subaddress(), (0, 4), "and does not repeat");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An index the chain already shows must not be handed out, even when
    /// this app never issued it: a CLI wallet's deposit address that was
    /// used once would otherwise be handed to a second payer.
    #[test]
    fn an_address_the_chain_has_used_is_never_handed_out() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.history.push(HistoryEntry {
            kind: EntryKind::In,
            height: 1_000_010,
            amount: 5,
            tx_hash: [7; 32],
            label: "received".to_string(),
            subaddress: Some((0, 12)),
            time: 0,
            fee: None,
            hex: None,
            note: None,
        });
        // Another account's index says nothing about account 0's.
        w.history.push(HistoryEntry {
            kind: EntryKind::In,
            height: 1_000_011,
            amount: 5,
            tx_hash: [8; 32],
            label: "received".to_string(),
            subaddress: Some((3, 15)),
            time: 0,
            fee: None,
            hex: None,
            note: None,
        });
        // Nothing was handed out, but three of account 0's addresses
        // exist, so the receive pane can walk to them.
        assert_eq!(w.issued_subaddresses(), 0);
        assert_eq!(w.known_subaddresses(), 12);
        assert_eq!(w.new_subaddress(), (0, 13));
        assert_eq!(w.known_subaddresses(), 13, "now it is the highest");
        assert_eq!(w.new_subaddress(), (0, 14));
    }

    /// An index past the scanned range has to widen the range and rewind.
    /// Handing out an address whose payments the scan never looks for
    /// would be worse than a rescan.
    #[test]
    fn an_address_past_the_scanned_range_widens_and_rewinds() {
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            1_000,
        );
        w.scanned = 2_000;
        let edge = w.subaddress_lookahead;
        for i in 1..=edge {
            assert_eq!(w.new_subaddress(), (0, i));
        }
        assert_eq!(w.scanned, 2_000, "inside the range costs no rescan");
        w.new_subaddress();
        assert_eq!(w.scanned, w.restore_height, "past it, the chain is re-read");
        assert_eq!(w.subaddress_lookahead, edge + 1 + SUBADDRESS_LOOKAHEAD);
    }

    /// `/fee` names have to survive both directions: a level chosen by
    /// name is the level the send is built at, and a bare `/fee` has to
    /// land on every level before coming back.
    #[test]
    fn fee_levels_round_trip_and_cycle() {
        for level in FeeLevel::ALL {
            assert_eq!(FeeLevel::from_name(level.name()), Some(level));
        }
        assert_eq!(FeeLevel::from_name("HIGH"), Some(FeeLevel::Elevated));
        assert_eq!(FeeLevel::from_name("unimportant"), Some(FeeLevel::Low));
        assert_eq!(FeeLevel::from_name("free"), None);
        assert_eq!(FeeLevel::default(), FeeLevel::Normal);
        let mut level = FeeLevel::Low;
        let mut seen = vec![level];
        for _ in 0..3 {
            level = level.next();
            seen.push(level);
        }
        assert_eq!(seen, FeeLevel::ALL.to_vec());
        assert_eq!(FeeLevel::Priority.next(), FeeLevel::Low, "wraps");
        assert_eq!(FeeLevel::Priority.priority(), FeePriority::Priority);
    }

    /// A batch is only worth building once every row pays something to
    /// someone new; the totals are what the review screen is built on.
    #[test]
    fn a_batch_is_checked_before_it_is_built() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let wallet = OpenWallet::new(keys, Network::Stagenet, 1);
        let addr = |minor: u32| {
            let s = wallet.address_for(Some((0, minor))).unwrap();
            MoneroAddress::from_str(Network::Stagenet, &s).unwrap()
        };
        let (a, b, c) = (addr(1), addr(2), addr(3));
        let three = [(a, 1_000), (b, 2_000), (c, 4_000)];
        assert_eq!(payment_total(&three), 7_000);
        assert!(check_payments(&three).is_ok());
        // One payment is still just a batch of one.
        assert!(check_payments(&[(a, 5)]).is_ok());
        assert_eq!(payment_total(&[(a, 5)]), 5);
        // Change is what the inputs leave after everyone is paid and the
        // fee is taken — never the fee folded into it.
        let est = fee_estimate(300, payment_total(&three), 10_000, 2);
        assert_eq!(est.total, 7_000);
        assert_eq!(est.change, 2_700);
        assert_eq!(est.total + est.fee + est.change, est.inputs_sum);

        assert!(check_payments(&[]).is_err(), "nobody to pay");
        assert!(check_payments(&[(a, 0)]).is_err(), "zero amount");
        let dup = [(a, 1), (b, 2), (a, 3)];
        assert_eq!(
            check_payments(&dup).unwrap_err(),
            "two rows pay the same address"
        );
    }

    /// The caps an agent lives under: a per-send ceiling, a rolling
    /// daily total over broadcast sends only, and zero meaning refuse
    /// everything. Unset is unlimited — the pre-cap behaviour.
    #[test]
    fn spend_caps_refuse_over_the_limit_and_count_only_broadcasts() {
        let hist_row = |kind: EntryKind, amount: u64, hash: u8, time: u64| HistoryEntry {
            kind,
            height: 0,
            amount,
            tx_hash: [hash; 32],
            label: "spent".to_string(),
            subaddress: None,
            time,
            fee: Some(1),
            hex: None,
            note: None,
        };
        const NOW: u64 = 1_800_000_000;
        // 2 XMR broadcast an hour ago, 1 XMR just outside the window,
        // a receipt inside it, and a duplicate row for the 2 XMR tx
        // (a rescan rebuilding the recorded send) which counts once.
        let history = vec![
            hist_row(EntryKind::Out, 2 * PICO, 1, NOW - 3_600),
            hist_row(EntryKind::Out, 2 * PICO, 1, NOW - 3_600),
            hist_row(EntryKind::Out, PICO, 2, NOW - SPEND_WINDOW_SECS - 1),
            hist_row(EntryKind::In, 5 * PICO, 3, NOW - 60),
            hist_row(EntryKind::Out, 7 * PICO, 4, 0),
        ];

        let none = SpendCaps::default();
        assert!(none.check(9_999 * PICO, &history, NOW).is_ok());
        // 2 XMR + 1 piconero fee from `hist_row`
        assert_eq!(none.sent_in_window(&history, NOW), 2 * PICO + 1);

        // The MCP fail-closed rule: with neither cap set and no explicit
        // uncapped opt-in, env resolution refuses everything. This is
        // the default a freshly spawned server now sees.
        let resolved = SpendCaps::resolve(Ok(None), Ok(None), false).unwrap();
        assert_eq!(resolved.per_send, Some(0));
        assert!(resolved.check(1, &history, NOW).is_err());
        let uncapped = SpendCaps::resolve(Ok(None), Ok(None), true).unwrap();
        assert!(uncapped.fully_unset());
        // A single cap set is honored as-is, no sentinel injected.
        let one = SpendCaps::resolve(Ok(Some(PICO)), Ok(None), false).unwrap();
        assert_eq!(one.per_send, Some(PICO));
        assert!(one.check(PICO, &history, NOW).is_ok());

        // A cap of zero refuses everything, including dust.
        let zero = SpendCaps {
            per_send: Some(0),
            daily: None,
        };
        assert!(zero.check(1, &history, NOW).is_err());
        assert!(zero.check(0, &history, NOW).is_ok());

        // Per-send: at the cap passes, one piconero over refuses and
        // the refusal names the variable.
        let per = SpendCaps {
            per_send: Some(PICO),
            daily: None,
        };
        assert!(per.check(PICO, &history, NOW).is_ok());
        let refused = per.check(PICO + 1, &history, NOW).unwrap_err();
        assert!(refused.contains("XMRTUI_MAX_SEND"), "{refused}");

        // Daily: 2 XMR + 1 piconero fee already sent leaves room for
        // PICO - 1 under a 3 XMR cap; a refused send adds nothing to
        // history, so it cannot eat the allowance either.
        let daily = SpendCaps {
            per_send: None,
            daily: Some(3 * PICO),
        };
        assert!(daily.check(PICO - 1, &history, NOW).is_ok());
        assert!(daily.check(PICO, &history, NOW).is_err());
        let refused = daily.check(2 * PICO, &history, NOW).unwrap_err();
        assert!(refused.contains("XMRTUI_DAILY_CAP"), "{refused}");
    }

    /// A sweep has to pay out exactly what the inputs leave after the
    /// fee: one piconero left over is a change output nobody asked for,
    /// and one piconero too much is a rejected transaction. The dust
    /// filter and the 10% fee guard are part of the same arithmetic.
    #[test]
    fn a_sweep_leaves_nothing_behind() {
        // Nothing left over, every time: amount and fee close the inputs.
        for (inputs, fee) in [(100_000u64, 300u64), (2_000_000_000, 1_400_000), (7, 6)] {
            let amount = swept_total(inputs, fee).unwrap();
            assert_eq!(amount + fee, inputs);
        }
        // A fee that eats the wallet has no amount to send.
        assert_eq!(swept_total(300, 300), None);
        assert_eq!(swept_total(299, 300), None);

        // Ten percent over the quote is the line; a tenth itself is
        // still a fee that was quoted.
        assert!(sweep_fee_sane(1_000, 1_000));
        assert!(sweep_fee_sane(1_000, 1_100));
        assert!(!sweep_fee_sane(1_000, 1_101));
        assert!(!sweep_fee_sane(1_000, 2_000));

        // The dust bound excludes outputs above it, and the 10-block
        // lock excludes outputs that are too young to spend — a bound of
        // zero would sweep nothing, not everything.
        assert!(sweep_takes(1_000, 100, false, false, 200, None));
        assert!(sweep_takes(1_000, 100, false, false, 200, Some(1_000)));
        assert!(!sweep_takes(1_001, 100, false, false, 200, Some(1_000)));
        assert!(
            !sweep_takes(1_000, 195, false, false, 200, Some(1_000)),
            "young"
        );
        assert!(
            sweep_takes(1_000, 190, false, false, 200, None),
            "10 blocks old"
        );
        assert!(
            !sweep_takes(1_000, 100, true, false, 200, None),
            "already spent"
        );
        // Frozen is a deliberate exclusion, like spent: no bound or age
        // makes a frozen output eligible again.
        assert!(!sweep_takes(1_000, 100, false, true, 200, None));
        assert!(!sweep_takes(1_000, 100, false, true, 200, Some(10_000)));
    }

    /// A sent transaction keeps the fee it paid and its own raw bytes
    /// across a save/open; an incoming payment has neither, and must not
    /// come back with a zero fee presented as a fact.
    #[test]
    fn a_sent_transaction_keeps_its_fee_and_hex() {
        let dir = std::env::temp_dir().join(format!("xmrtui-sent-{}", std::process::id()));
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("s.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        w.history.push(HistoryEntry {
            kind: EntryKind::In,
            height: 1_000_002,
            amount: 5,
            tx_hash: [1; 32],
            label: "received".to_string(),
            subaddress: None,
            time: 0,
            fee: None,
            hex: None,
            note: None,
        });
        w.history.push(HistoryEntry {
            kind: EntryKind::Out,
            height: 1_000_003,
            amount: 5,
            tx_hash: [2; 32],
            label: "sent".to_string(),
            subaddress: None,
            time: 0,
            fee: Some(30_000_000),
            hex: Some("deadbeef".to_string()),
            note: None,
        });
        save(&w).expect("save");
        let opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.history[0].fee, None);
        assert_eq!(opened.history[0].hex, None);
        assert_eq!(opened.history[1].fee, Some(30_000_000));
        assert_eq!(opened.history[1].hex.as_deref(), Some("deadbeef"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A send recorded at broadcast is pending (height 0) until a block
    /// names its hash. The tip it was built against is not evidence, so
    /// nothing else may confirm it — and a pending row has no block to
    /// date, so the time backfill must skip it.
    #[test]
    fn a_pending_send_confirms_only_on_its_own_hash() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.history.push(HistoryEntry {
            kind: EntryKind::Out,
            height: 0,
            amount: 5,
            tx_hash: [7; 32],
            label: "sent to 4AdUndXh".to_string(),
            subaddress: None,
            time: 0,
            fee: Some(30_000_000),
            hex: Some("deadbeef".to_string()),
            note: None,
        });
        assert!(
            w.heights_needing_time(8).is_empty(),
            "a pending send has no block to ask for a time"
        );
        assert_eq!(
            w.confirm_pending(&[[8; 32]], 1_000_010, 1_700_000_000),
            0,
            "another transaction is not this one"
        );
        assert_eq!(w.history[0].height, 0);
        assert_eq!(w.confirm_pending(&[[7; 32]], 1_000_010, 1_700_000_000), 1);
        assert_eq!(w.history[0].height, 1_000_010);
        assert_eq!(w.history[0].time, 1_700_000_000);
        assert_eq!(
            w.confirm_pending(&[[7; 32]], 1_000_020, 1),
            0,
            "a confirmed entry is not moved a second time"
        );
        assert_eq!(w.history[0].height, 1_000_010);
    }

    /// A note is the one field the chain cannot fill in, so it has to
    /// survive a save/open exactly as typed, and clearing it has to be a
    /// change the file records rather than a value that lingers.
    #[test]
    fn a_note_survives_a_save_and_clears() {
        let dir = std::env::temp_dir().join(format!("xmrtui-note-{}", std::process::id()));
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("n.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        w.history.push(HistoryEntry {
            kind: EntryKind::In,
            height: 1_000_002,
            amount: 5,
            tx_hash: [9; 32],
            label: "received".to_string(),
            subaddress: None,
            time: 0,
            fee: None,
            hex: None,
            note: None,
        });
        let hash = hex::encode([9u8; 32]);
        assert!(w.set_note(&hash, "  rent, march  "), "found by hash");
        assert_eq!(w.history[0].note.as_deref(), Some("rent, march"));
        assert_eq!(
            w.history[0].label, "received",
            "a note leaves the wallet's own label alone"
        );
        assert!(!w.set_note("00", "nope"), "short hash is not a lookup");
        assert!(!w.set_note(&hex::encode([8u8; 32]), "nope"), "unknown tx");

        save(&w).expect("save");
        let mut opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.history[0].note.as_deref(), Some("rent, march"));

        assert!(opened.set_note(&hash, "   "), "blank clears");
        assert_eq!(opened.history[0].note, None);
        save(&opened).expect("save");
        let cleared = open(&w.file, "pw", None).expect("open");
        assert_eq!(cleared.history[0].note, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The cap is characters: a note of multi-byte characters is cut
    /// between characters, never inside one.
    #[test]
    fn a_note_is_capped_without_splitting_characters() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.history.push(HistoryEntry {
            kind: EntryKind::In,
            height: 1_000_002,
            amount: 5,
            tx_hash: [4; 32],
            label: "received".to_string(),
            subaddress: None,
            time: 0,
            fee: None,
            hex: None,
            note: None,
        });
        assert!(w.set_note(&hex::encode([4u8; 32]), &"é".repeat(NOTE_MAX + 50)));
        let note = w.history[0].note.as_deref().expect("note");
        assert_eq!(note.chars().count(), NOTE_MAX);
        assert!(note.chars().all(|c| c == 'é'));
    }

    /// The export is for accounting: exact header, RFC 4180 quoting, an
    /// empty fee and an empty time when the wallet does not know them,
    /// and nothing invented to fill the holes.
    #[test]
    fn a_csv_export_quotes_and_leaves_unknown_fields_empty() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        assert_eq!(
            export_csv(&w),
            "direction,amount_xmr,fee_xmr,height,time_utc,txid,subaddress,note\n",
            "an empty history is the header, not an empty file"
        );

        w.history.push(HistoryEntry {
            kind: EntryKind::In,
            height: 2_845_098,
            amount: 2_500_000_000_000,
            tx_hash: [1; 32],
            label: "received".to_string(),
            subaddress: None,
            time: 0,
            fee: None,
            hex: None,
            note: None,
        });
        w.history.push(HistoryEntry {
            kind: EntryKind::Out,
            height: 2_840_010,
            amount: 500_000_000_000,
            tx_hash: [2; 32],
            label: "sent".to_string(),
            subaddress: Some((0, 3)),
            time: 1_700_000_000,
            fee: Some(30_000_000),
            hex: None,
            note: Some("rent, \"march\"".to_string()),
        });
        let csv = export_csv(&w);
        let mut lines = csv.lines();
        assert_eq!(
            lines.next(),
            Some("direction,amount_xmr,fee_xmr,height,time_utc,txid,subaddress,note")
        );
        let incoming = format!(
            "in,2.500000000000,,2845098,,{},main,",
            hex::encode([1u8; 32])
        );
        assert_eq!(
            lines.next(),
            Some(incoming.as_str()),
            "unknown fee and time are empty, and main is named"
        );
        let outgoing = format!(
            "out,0.500000000000,0.000030000000,2840010,2023-11-14T22:13:20Z,{},0/3,\"rent, \"\"march\"\"\"",
            hex::encode([2u8; 32])
        );
        assert_eq!(
            lines.next(),
            Some(outgoing.as_str()),
            "a comma and a quote force quoting, quotes doubled"
        );
        assert_eq!(lines.next(), None);
    }

    /// Block times survive a save/open, and a file that has none is dated
    /// by the backfill rather than rendered as 1970.
    #[test]
    fn history_times_survive_a_save_and_can_be_backfilled() {
        let dir = std::env::temp_dir().join(format!("xmrtui-times-{}", std::process::id()));
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("t.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        for (i, (kind, height, time)) in [
            (EntryKind::In, 1_000_002u64, 1_700_000_000u64),
            (EntryKind::Out, 1_000_003, 1_699_900_000),
        ]
        .into_iter()
        .enumerate()
        {
            w.history.push(HistoryEntry {
                kind,
                height,
                amount: 5,
                tx_hash: [i as u8 + 1; 32],
                label: "x".to_string(),
                subaddress: None,
                time,
                fee: None,
                hex: None,
                note: None,
            });
        }
        save(&w).expect("save");
        let mut opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.history[0].time, 1_700_000_000);
        assert_eq!(opened.history[1].time, 1_699_900_000);

        // A file written before times were kept: nothing is invented, and
        // the backfill dates each distinct height once.
        for h in &mut opened.history {
            h.time = 0;
        }
        save(&opened).expect("save");
        let mut opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.history[0].time, 0);
        assert_eq!(opened.heights_needing_time(8), vec![1_000_002, 1_000_003]);
        assert_eq!(opened.heights_needing_time(1), vec![1_000_002]);
        assert_eq!(opened.apply_times(&[(1_000_002, 11), (1_000_003, 22)]), 2);
        assert_eq!(opened.history[1].time, 22);
        assert!(opened.heights_needing_time(8).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `/rescan` moves the cursor and drops a restore hint, so the next
    /// batch starts from the height the user picked.
    #[test]
    fn rescanning_from_a_height_restarts_the_scan() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.scanned = 1_100_000;
        w.fast = Some(FastScan {
            lo: 1_190_000,
            done: 1_200_000,
        });
        w.start_hint = "2026-01-29".to_string();
        w.start_at_tip = true;
        w.rescan_from(1_050_000);
        assert_eq!(w.restore_height, 1_050_000);
        assert_eq!(w.scanned, 1_050_000);
        assert_eq!(w.fast, None);
        assert!(w.start_hint.is_empty(), "the hint cannot outlive a rescan");
        assert!(!w.start_at_tip);
        // Tip close enough that no near-tip pass opens: the very next
        // batch comes from the chosen height.
        let plan = next_batch(&w, 1_051_000, 500);
        assert_eq!(plan.phase, ScanPhase::Plain);
        assert_eq!(plan.from, 1_050_000);
    }

    /// A batch planned before a rescan belongs to the old cursor, and
    /// applying it would skip the blocks between the two heights.
    #[test]
    fn a_batch_planned_before_a_rescan_is_dropped() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.scanned = 1_100_000;
        let tip = 1_200_000;
        let plan = next_batch(&w, tip, 500);
        let fetched = FetchedBatch {
            to: plan.from,
            blocks: vec![],
        };
        // The user picks an earlier height while that batch is in flight.
        w.rescan_from(1_050_000);
        let step = apply_batch(&mut w, plan, fetched, tip).expect("apply");
        assert!(step.stale, "the batch is not applied");
        assert_eq!(step.new_outputs, 0);
        assert_eq!(w.scanned, 1_050_000, "the rescan's cursor is kept");
        // A plan made after the rescan applies normally.
        let plan = next_batch(&w, tip, 500);
        let fetched = FetchedBatch {
            to: plan.from,
            blocks: vec![],
        };
        let step = apply_batch(&mut w, plan, fetched, tip).expect("apply");
        assert!(!step.stale);
    }

    /// wallet2 keeps `SUBADDRESS_LOOKAHEAD` minors clear of the highest
    /// index it has seen; the same rule keeps a wallet handing out deposit
    /// addresses from going blind at the 200th.
    #[test]
    fn the_scanned_range_grows_past_used_subaddresses() {
        // Comfortably inside the range: nothing to do.
        assert_eq!(widened_range(0, 150, 50, 200), None);
        assert_eq!(widened_range(3, 40, 50, 200), None);
        // An address on the last minor keeps a full lookahead of room.
        assert_eq!(widened_range(0, 199, 50, 200), Some((50, 400)));
        // An account at the edge widens the account range too.
        assert_eq!(widened_range(49, 0, 50, 200), Some((100, 200)));
        // Both at once.
        assert_eq!(widened_range(49, 200, 50, 200), Some((100, 401)));
        // And it cannot overflow on a corrupt index.
        assert_eq!(
            widened_range(u32::MAX, u32::MAX, u32::MAX, u32::MAX),
            Some((u32::MAX, u32::MAX))
        );
    }

    /// Registering is idempotent and only derives what is new, so the
    /// first batch of a session pays for the range once.
    #[test]
    fn registering_a_range_derives_only_what_is_new() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut scanner = Scanner::new(keys.view_pair());
        assert!(register_subaddresses(&mut scanner, (0, 0), 2, 3));
        assert!(!register_subaddresses(&mut scanner, (2, 3), 2, 3));
        assert!(!register_subaddresses(&mut scanner, (2, 3), 1, 1));
        assert!(register_subaddresses(&mut scanner, (2, 3), 3, 4));
    }

    /// One live process per wallet file: a terminal that dies must not
    /// leave an invisible scanner fighting the next launch over the same
    /// checkpoint.
    #[test]
    fn one_live_process_per_wallet_file() {
        let dir = tmp_dir("lock");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 0);
        w.file = dir.join("held.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        save(&w).expect("save");
        let first = open_locked(&w.file, "pw", None).expect("first holder");
        let err = match open_locked(&w.file, "pw", None) {
            Ok(_) => panic!("a second handle must be refused"),
            Err(e) => e,
        };
        assert!(err.contains("another xmrtui process"), "{err}");
        assert!(
            err.contains(&std::process::id().to_string()),
            "names the holder: {err}"
        );
        drop(first);
        open_locked(&w.file, "pw", None).expect("released with the holder");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "xmrtui-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ))
    }

    /// The restore field takes what a person actually knows. A height is
    /// usable immediately; a date or txid is only a hint until a daemon
    /// answers, and neither may be mistaken for the other.
    #[test]
    fn restore_field_parses_height_date_and_txid() {
        assert_eq!(
            parse_restore_start(" 3100000 "),
            Ok(RestoreStart::Height(3_100_000))
        );
        assert_eq!(parse_restore_start("0"), Ok(RestoreStart::Height(0)));
        assert_eq!(
            parse_restore_start("2021-05-04"),
            Ok(RestoreStart::Hint(StartHint::Date(1_620_086_400)))
        );
        assert_eq!(
            parse_restore_start("2021/05/04"),
            parse_restore_start("2021-05-04")
        );
        let txid = "ab".repeat(32);
        assert_eq!(
            parse_restore_start(&txid),
            Ok(RestoreStart::Hint(StartHint::Txid([0xab; 32])))
        );
        // Hex case is not a different transaction.
        assert_eq!(
            parse_restore_start(&txid.to_uppercase()),
            parse_restore_start(&txid)
        );
        for bad in ["", "soon", "2021-02-30", "2021-13-01", "1860-01-01", "12ab"] {
            assert!(parse_restore_start(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn date_to_unix_is_utc_midnight() {
        assert_eq!(date_to_unix("1970-01-01"), Some(0));
        assert_eq!(date_to_unix("2000-01-01"), Some(946_684_800));
        assert_eq!(date_to_unix("2024-02-29"), Some(1_709_164_800));
        assert_eq!(date_to_unix("2023-02-29"), None, "2023 is not a leap year");
        assert_eq!(date_to_unix("2021-05"), Some(1_619_827_200), "01 May");
        assert_eq!(date_to_unix("2021"), Some(1_609_459_200), "01 Jan");
    }

    /// The index is the only free source: it must keep the earliest
    /// receive, stay per-address, and not be poisoned by a bad line.
    #[test]
    fn restore_index_remembers_the_earliest_receive() {
        let dir = tmp_dir("index");
        let path = dir.join("restore-index");
        let a = VECTOR_ADDRESS;
        let b = "44AFFq5kSiGBoZ4NMDwYtN18obc8AemS33DBLWs3H7otXft3XjrpDtQGv7SqSsaBYBb98uNbr2VBBEt7f2wfn3RVGQBEP3A";
        assert_eq!(indexed_restore_height_in(&path, a), None, "no index yet");
        remember_restore_height_in(&path, a, 2_500_000).expect("write index");
        assert_eq!(indexed_restore_height_in(&path, a), Some(2_500_000));
        // A later receive must never move the start forward...
        remember_restore_height_in(&path, a, 2_600_000).expect("merge");
        assert_eq!(indexed_restore_height_in(&path, a), Some(2_500_000));
        // ...but an earlier one is new information.
        remember_restore_height_in(&path, a, 2_400_000).expect("merge");
        assert_eq!(indexed_restore_height_in(&path, a), Some(2_400_000));
        assert_eq!(indexed_restore_height_in(&path, b), None, "per address");
        remember_restore_height_in(&path, b, 1_000_000).expect("write index");
        // A hand-edited or truncated line must not hide the valid ones.
        let body = std::fs::read_to_string(&path).expect("read index");
        std::fs::write(&path, format!("garbage\nzzzz 1_000\n{body}")).expect("corrupt index");
        assert_eq!(indexed_restore_height_in(&path, a), Some(2_400_000));
        assert_eq!(indexed_restore_height_in(&path, b), Some(1_000_000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A wallet restored by date or txid is saved before any daemon is
    /// reachable, so the hint has to survive the file and clear once the
    /// height is known.
    #[test]
    fn pending_restore_hint_survives_save_open() {
        let dir = tmp_dir("hint");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Mainnet, 0);
        w.file = dir.join("hinted.xmrw");
        w.password = Zeroizing::new("hint-pw".to_string());
        w.start_hint = "2021-05-04".to_string();
        save(&w).expect("save hinted wallet");
        let mut opened = open(&w.file, "hint-pw", None).expect("open hinted wallet");
        assert_eq!(opened.start_hint, "2021-05-04");
        assert_eq!(opened.scanned, 0, "no height until the daemon answers");
        opened.start_hint.clear();
        opened.restore_height = 1_620_000;
        opened.scanned = 1_620_000;
        save(&opened).expect("save resolved wallet");
        let reopened = open(&opened.file, "hint-pw", None).expect("reopen");
        assert_eq!(reopened.start_hint, "");
        assert_eq!(reopened.restore_height, 1_620_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A wallet generated here has nothing to find in any block that
    /// already exists, and no tip exists to compare against before a
    /// daemon answers. Both halves have to survive the file, or the first
    /// scan quietly starts at genesis again.
    #[test]
    fn new_wallet_starts_at_tip_not_genesis() {
        let w = OpenWallet::new_at_tip(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Mainnet,
            3_000_000,
        );
        assert_eq!(w.restore_height, 3_000_001, "first block after the tip");
        assert_eq!(w.scanned, 3_000_001, "nothing to scan yet");
        assert!(!w.start_at_tip, "the height is already known");

        let dir = tmp_dir("newtip");
        let mut w = OpenWallet::new_at_tip(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Mainnet,
            0,
        );
        assert!(
            w.start_at_tip,
            "no tip yet: the intent travels with the file"
        );
        assert_eq!(w.scanned, 0);
        w.file = dir.join("fresh.xmrw");
        w.password = Zeroizing::new("fresh-pw".to_string());
        save(&w).expect("save fresh wallet");
        let mut opened = open(&w.file, "fresh-pw", None).expect("open fresh wallet");
        assert!(opened.start_at_tip, "flag survives the file");
        // Applied at first connect, then never again.
        opened.restore_height = 3_000_001;
        opened.scanned = 3_000_001;
        opened.start_at_tip = false;
        save(&opened).expect("save applied wallet");
        let reopened = open(&opened.file, "fresh-pw", None).expect("reopen");
        assert!(!reopened.start_at_tip, "cleared once applied");
        assert_eq!(reopened.restore_height, 3_000_001);
        assert_eq!(reopened.scanned, 3_000_001);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Drive the planner the way `sync_once` does, without a daemon:
    /// returns the ranges scanned, in order, and the final state.
    fn drive(
        restore: u64,
        tip: u64,
        batch: u64,
    ) -> (Vec<(ScanPhase, u64, u64)>, u64, Option<FastScan>) {
        let (mut scanned, mut fast) = (restore, None);
        let mut done = vec![];
        for _ in 0..1_000_000 {
            let plan = scan_plan(restore, scanned, fast, tip, batch);
            let to = plan.from + plan.count;
            if plan.count > 0 {
                done.push((plan.phase, plan.from, to));
            }
            let (nf, ns) = apply_scan(plan.fast, scanned, plan.phase, to);
            fast = nf;
            scanned = ns;
            if fast.is_none() && scanned > tip {
                break;
            }
        }
        (done, scanned, fast)
    }

    /// The whole point: a restore with no birthday looks near the tip
    /// first, so a recent deposit shows up in seconds instead of days.
    #[test]
    fn two_phase_scan_starts_in_the_recent_window() {
        let tip = 3_000_000;
        let plan = scan_plan(0, 0, None, tip, 25);
        let lo = tip - FAST_WINDOW;
        assert_eq!(plan.phase, ScanPhase::Recent);
        assert_eq!(plan.fast, Some(FastScan { lo, done: lo }));
        assert_eq!((plan.from, plan.count), (lo, 25));
        // Provisional until the two regions meet: the balance may be
        // missing old outputs, and their spends cannot be matched yet.
        let (fast, scanned) = apply_scan(plan.fast, 0, plan.phase, lo + 25);
        assert!(fast.is_some_and(|f| scanned < f.lo));
    }

    /// Every block from the restore height to the tip is scanned exactly
    /// once: the window is not a shortcut that leaves a hole behind.
    #[test]
    fn two_phase_scan_covers_the_chain_once() {
        let (restore, tip, batch) = (1_000u64, 60_000u64, 7u64);
        let (steps, scanned, fast) = drive(restore, tip, batch);
        assert!(fast.is_none(), "the window is joined at the end");
        assert_eq!(scanned, tip + 1);

        let mut covered = vec![0u32; (tip + 1 - restore) as usize];
        for (phase, from, to) in &steps {
            assert!(
                from >= &restore && to <= &(tip + 1),
                "{phase:?} {from}..{to} out of range"
            );
            for h in *from..*to {
                covered[(h - restore) as usize] += 1;
            }
        }
        assert!(
            covered.iter().all(|&n| n == 1),
            "a block was skipped or rescanned"
        );

        // The window is filled before the backfill touches the gap.
        let first_backfill = steps
            .iter()
            .position(|(p, _, _)| *p == ScanPhase::Backfill)
            .expect("a backfill happens");
        let window = tip - FAST_WINDOW;
        assert!(steps[..first_backfill]
            .iter()
            .all(|(_, _, to)| *to <= tip + 1));
        assert!(steps[first_backfill..]
            .iter()
            .all(|(_, from, _)| *from >= restore));
        assert!(steps[..first_backfill]
            .iter()
            .any(|(_, from, _)| *from >= window));
    }

    /// A wallet generated here starts after the tip, so there is no gap
    /// to skip and the scan stays a single cursor.
    #[test]
    fn new_wallet_at_tip_has_no_two_phase() {
        let tip = 3_000_000;
        let plan = scan_plan(tip + 1, tip + 1, None, tip, 25);
        assert_eq!(plan.phase, ScanPhase::Plain);
        assert_eq!(plan.fast, None);
        assert_eq!(plan.count, 0, "nothing at or below the tip can be ours");
    }

    /// A cursor already inside the window must not be dragged backwards
    /// to rescan it: an older wallet catching up after a year offline.
    #[test]
    fn cursor_inside_the_window_is_not_rescanned() {
        let tip = 3_000_000;
        let scanned = tip - 1_000;
        let plan = scan_plan(0, scanned, None, tip, 25);
        assert_eq!(plan.phase, ScanPhase::Plain);
        assert_eq!(plan.from, scanned);
    }

    /// The near-tip pass, the gap and the join all survive the file, so
    /// quitting mid-backfill resumes instead of restarting.
    #[test]
    fn two_phase_state_survives_the_file() {
        let dir = tmp_dir("twophase");
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Mainnet,
            0,
        );
        w.scanned = 40_000;
        w.fast = Some(FastScan {
            lo: 2_950_000,
            done: 2_951_200,
        });
        assert!(w.is_partial());
        // The window is still short of the tip, so it is topped up first.
        assert_eq!(w.phase(3_000_000), ScanPhase::Recent);
        assert_eq!(w.scan_progress(3_000_000), (41_200, 3_000_001));
        assert_eq!(w.phase_progress(3_000_000), (1_200, 50_001));
        w.fast = Some(FastScan {
            lo: 2_950_000,
            done: 3_000_001,
        });
        assert_eq!(w.phase(3_000_000), ScanPhase::Backfill);
        assert_eq!(w.phase_progress(3_000_000), (40_000, 2_950_000));
        w.file = dir.join("partial.xmrw");
        w.password = Zeroizing::new("partial-pw".to_string());
        save(&w).expect("save");

        let opened = open(&w.file, "partial-pw", None).expect("open");
        assert_eq!(opened.fast, w.fast);
        assert_eq!(opened.scanned, 40_000);
        assert!(opened.is_partial());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A node that only accepts single JSON-RPC objects (Cuprate answers a
    /// batch with a plain-text 400) must still be connectable. `MoneroDaemon
    /// ::new` probes `/json_rpc` with a batch and fails the whole connection
    /// when the reply isn't JSON; the vendored transport answers that probe as
    /// "batches unsupported" instead. This is the difference between `/local`
    /// being usable and every connect ending in "invalid node".
    #[tokio::test]
    async fn a_node_that_rejects_batch_requests_still_connects() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let body = "Failed to deserialize the JSON body into the target type: \
                                invalid type: sequence, expected struct Request";
                    let _ = sock
                        .write_all(
                            format!(
                                "HTTP/1.1 400 Bad Request\r\ncontent-type: text/plain\r\n\
                                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await;
                });
            }
        });

        let daemon = SimpleRequestTransport::new(format!("http://{addr}")).await;
        assert!(
            daemon.is_ok(),
            "a batch-only failure must not refuse the node: {:?}",
            daemon.err()
        );
    }

    /// Cuprate's axum JSON extractor rejects a body without a JSON
    /// `Content-Type` (415), which broke block 0 and every fallback route
    /// while monerod accepted the same headerless request.
    #[tokio::test]
    async fn json_rpc_requests_declare_their_content_type() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (seen, mut headers) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let seen = seen.clone();
                tokio::spawn(async move {
                    // Keep-alive: the client may put both calls on this
                    // connection, so read requests until it goes away.
                    let mut pending: Vec<u8> = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        let (end, len) = loop {
                            if let Some(end) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
                                let head =
                                    String::from_utf8_lossy(&pending[..end]).to_ascii_lowercase();
                                let len = head
                                    .lines()
                                    .find_map(|l| l.strip_prefix("content-length:"))
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                                    .unwrap_or(0);
                                if pending.len() >= end + 4 + len {
                                    break (end, len);
                                }
                            }
                            let n = sock.read(&mut chunk).await.unwrap_or(0);
                            if n == 0 {
                                return;
                            }
                            pending.extend_from_slice(&chunk[..n]);
                        };
                        let request: Vec<u8> = pending.drain(..end + 4 + len).collect();
                        let head = String::from_utf8_lossy(&request).to_string();
                        let is_batch = head
                            .split_once("\r\n\r\n")
                            .is_some_and(|(_, body)| body.trim_start().starts_with('['));
                        let json = head
                            .to_ascii_lowercase()
                            .contains("content-type: application/json");
                        let _ = seen.send(json);
                        let body = if is_batch {
                            // What the vendored transport answers for a node
                            // that refuses the batch probe.
                            r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32700,"message":"Parse error"}}"#
                        } else {
                            r#"{"jsonrpc":"2.0","id":0,"result":"418015bb9ae982a1975da7d79277c2705727a56894ba0fb246adaabb1f4632e3"}"#
                        };
                        let _ = sock
                            .write_all(
                                format!(
                                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                                     content-length: {}\r\n\r\n{body}",
                                    body.len()
                                )
                                .as_bytes(),
                            )
                            .await;
                    }
                });
            }
        });

        let daemon = SimpleRequestTransport::new(format!("http://{addr}"))
            .await
            .unwrap();
        daemon
            .json_rpc_call("on_get_block_hash", Some("[0]".to_owned()), 0)
            .await
            .unwrap();

        // The batch probe and the single call both carry the header.
        assert_eq!(headers.recv().await, Some(true), "batch probe");
        assert_eq!(headers.recv().await, Some(true), "single call");
    }

    /// The timestamp search is where a silently-late answer would hide
    /// funds, so pin it against a synthetic 120s-block chain.
    #[tokio::test]
    async fn height_search_finds_first_block_at_or_after_timestamp() {
        const GENESIS: u64 = 1_600_000_000;
        const TIP: u64 = 1_000;
        for target in [0u64, 1, 5, 119, 120, 121, 601, 120_000] {
            let want = if target <= GENESIS {
                0
            } else {
                (target - GENESIS).div_ceil(120)
            };
            let got = search_height(TIP, target, |h| async move {
                Ok::<u64, String>(GENESIS + h * 120)
            })
            .await
            .unwrap();
            assert_eq!(got, want.min(TIP), "timestamp {target}");
        }
    }

    /// Live: both daemon-backed sources against real chain data. A height
    /// from a timestamp must land on that block (or the one before it,
    /// same-second blocks), and a txid must come back with its own block.
    #[tokio::test]
    #[ignore]
    async fn live_restore_height_sources() {
        use monero_wallet::interface::{ProvidesBlockchainMeta, ProvidesUnvalidatedBlockchain};
        use std::time::Duration;
        let mut daemon = None;
        let mut url = String::new();
        for r in crate::nodes::for_network_idx(0) {
            if r.label == "localhost" {
                continue;
            }
            let candidate = r.url();
            if let Ok(Ok(d)) = tokio::time::timeout(
                Duration::from_secs(10),
                SimpleRequestTransport::new(candidate.clone()),
            )
            .await
            {
                daemon = Some(d);
                url = candidate;
                break;
            }
        }
        let daemon = daemon.expect("no reachable node");
        let tip = daemon.latest_block_number().await.expect("tip") as u64;
        let probe = tip.saturating_sub(1_000);
        let block = ProvidesUnvalidatedBlockchain::block_by_number(&daemon, probe as usize)
            .await
            .expect("block");
        let ts = block.header.timestamp;
        let h = height_for_timestamp(&url, tip, ts).await.expect("height");
        assert!(
            h <= probe && probe - h < 5,
            "{url}: timestamp {ts} -> {h}, block {probe}"
        );
        match block.transactions.first() {
            Some(txid) => {
                let got = height_of_transaction(&url, &hex::encode(txid))
                    .await
                    .expect("txid height");
                assert_eq!(got, probe, "{url}: txid in block {probe}");
                println!("OK   {url} ts {ts} -> {h}, txid -> {got}");
            }
            None => println!("SKIP {url}: block {probe} has no non-miner tx"),
        }

        // The whole hint path as the UI drives it: a date typed at restore
        // time, saved before any daemon exists, then resolved after the
        // wallet is reopened — the height must land in 2021.
        let dir = tmp_dir("live-hint");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Mainnet, 0);
        w.file = dir.join("hinted.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        w.start_hint = "2021-05-04".to_string();
        save(&w).expect("save hinted");
        let mut w = open(&w.file, "pw", Some(Network::Mainnet)).expect("open hinted");
        assert_eq!(w.scanned, 0);
        let h = resolve_restore_start(&url, &w.start_hint, tip)
            .await
            .expect("resolve date");
        assert!(
            (2_300_000..2_400_000).contains(&h),
            "{url}: 2021-05-04 -> {h}"
        );
        w.restore_height = h;
        w.scanned = h;
        w.start_hint.clear();
        save(&w).expect("save resolved");
        let again = open(&w.file, "pw", None).expect("reopen");
        assert_eq!(again.scanned, h);
        assert!(again.start_hint.is_empty(), "hint must clear once resolved");
        println!("OK   {url} 2021-05-04 -> {h} (saved, reopened)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Live health map of every curated remote: transport, tip, and the
    /// exact block-fetch step `scan_batch` starts with. Run explicitly:
    /// `cargo test -p xmrtui-core -- --ignored live_ --nocapture`.
    /// Skipped otherwise: needs network and public RPCs.
    #[tokio::test]
    #[ignore]
    async fn live_scannable_block_probe() {
        use monero_wallet::interface::{ProvidesBlockchainMeta, ProvidesUnvalidatedBlockchain};
        use std::time::Duration;
        for r in crate::nodes::for_network_idx(0) {
            if r.label == "localhost" {
                continue;
            }
            let url = r.url();
            let one = async {
                let daemon = SimpleRequestTransport::with_custom_timeout(
                    url.clone(),
                    Duration::from_secs(8),
                )
                .await
                .map_err(|e| format!("transport: {e:?}"))?;
                let tip = daemon
                    .latest_block_number()
                    .await
                    .map_err(|e| format!("tip: {e:?}"))? as u64;
                let block = ProvidesUnvalidatedBlockchain::block_by_number(
                    &daemon,
                    tip.saturating_sub(2) as usize,
                )
                .await
                .map_err(|e| format!("block: {e:?}"))?;
                Ok::<_, String>((tip, block.transactions.len()))
            };
            match tokio::time::timeout(Duration::from_secs(15), one).await {
                Ok(Ok((tip, txs))) => println!("OK   {url} tip {tip} block-txs {txs}"),
                Ok(Err(e)) => println!("FAIL {url} {e}"),
                Err(_) => println!("FAIL {url} outer timeout"),
            }
        }
    }

    /// Live end-to-end scan: fresh wallet near the tip, one real
    /// `sync_once` (the exact call `scan_loop` makes), assert the scan
    /// position advances. Run explicitly with `-- --ignored live_`.
    #[tokio::test]
    #[ignore]
    async fn live_scan_batch_advances() {
        use monero_wallet::interface::ProvidesBlockchainMeta;
        use std::time::Duration;
        let url = "http://xmr-node.cakewallet.com:18081".to_string();
        let daemon =
            SimpleRequestTransport::with_custom_timeout(url.clone(), Duration::from_secs(10))
                .await
                .expect("transport");
        let tip = daemon.latest_block_number().await.expect("tip") as u64;
        let (keys, _) = Keys::generate_mnemonic();
        let mut w = OpenWallet::new(keys, Network::Mainnet, tip.saturating_sub(12));
        let lanes = FetchLanes::connect(&url, daemon.clone(), FETCH_LANES - 1).await;
        let step =
            tokio::time::timeout(Duration::from_secs(120), sync_once(&lanes, &mut w, tip, 10))
                .await
                .expect("batch timeout")
                .expect("sync_once");
        assert!(w.scanned >= tip.saturating_sub(2), "scanned {}", w.scanned);
        assert!(!w.is_partial(), "a 12-block catch-up needs no window");
        println!("scanned to {} (+{} outputs)", step.to, step.new_outputs);
    }

    /// Live: the RingCT output index we advance ourselves must match what
    /// the daemon reports per block, or scanned outputs are stored at the
    /// wrong place on the chain. Run explicitly with
    /// `cargo test -p xmrtui-core -- --ignored live_output_index --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn live_output_index_matches_daemon() {
        use monero_wallet::interface::ProvidesBlockchainMeta;
        use std::time::Duration;
        let url = "http://xmr-node.cakewallet.com:18081".to_string();
        let daemon =
            SimpleRequestTransport::with_custom_timeout(url.clone(), Duration::from_secs(15))
                .await
                .expect("transport");
        let tip = daemon.latest_block_number().await.expect("tip") as u64;
        let from = tip.saturating_sub(15);
        let blocks = fetch_chunk(
            &daemon,
            from,
            tip,
            &std::sync::atomic::AtomicBool::new(true),
        )
        .await
        .expect("chunk");
        assert_eq!(blocks.len() as u64, tip - from + 1);
        for (i, scannable) in blocks.iter().enumerate() {
            // Ask the daemon directly for the block's first RingCT output:
            // the miner transaction, then the block's transactions in order.
            let miner = scannable.block.miner_transaction();
            let miner_is_ringct = !matches!(miner, Transaction::V1 { .. });
            let mut expected = None;
            if miner_is_ringct && !miner.prefix().outputs.is_empty() {
                expected = Some(
                    ProvidesUnvalidatedOutputs::output_indexes(&daemon, miner.hash())
                        .await
                        .expect("miner indexes")[0],
                );
            } else {
                for (hash, tx) in scannable
                    .block
                    .transactions
                    .iter()
                    .zip(&scannable.transactions)
                {
                    if matches!(tx, Transaction::V1 { .. }) || tx.prefix().outputs.is_empty() {
                        continue;
                    }
                    expected = Some(
                        ProvidesUnvalidatedOutputs::output_indexes(&daemon, *hash)
                            .await
                            .expect("indexes")[0],
                    );
                    break;
                }
            }
            assert_eq!(
                scannable.output_index_for_first_ringct_output,
                expected,
                "block {} of {} ({from}..={tip}, position {i})",
                scannable.block.number(),
                tip + 1
            );
        }
        println!("OK   {url} {from}..={tip}: derived indexes match get_o_indexes");
    }

    #[test]
    fn list_wallets_sorted_xmrw_only() {
        let dir = std::env::temp_dir().join(format!("xmrtui-list-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // Missing directory is empty, not an error.
        assert!(list_wallets_in(&dir).is_empty());
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["zed.xmrw", "amy.xmrw", "notes.txt", "mid.xmrw.bak"] {
            std::fs::write(dir.join(n), b"x").unwrap();
        }
        assert_eq!(list_wallets_in(&dir), vec!["amy", "zed"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_node_that_closes_the_bulk_channel_is_not_a_dead_node() {
        // Cuprated logs `Interface error (Hyper(hyper::Error(ChannelClosed)))`
        // when the client drops a `get_blocks.bin` response it gave up on.
        // That is the bulk path being slow, not the node being gone: the
        // scan has to fall back to per-block JSON instead of backing off.
        assert!(bulk_gave_up(
            "Interface error (Hyper(hyper::Error(ChannelClosed, \"channel closed\")))"
        ));
        assert!(bulk_gave_up("bulk download timed out"));
        assert!(bulk_gave_up("blocks 1-250: connection reset by peer"));
        // A refusal that says what is wrong is not a reason to abandon it.
        assert!(!bulk_gave_up("wallet is not open"));
        assert!(!bulk_gave_up("blocks 1-250: hash mismatch at 17"));
    }

    #[test]
    fn mnemonic_bad_checksum_rejected() {
        // Fixed words rather than a shuffled random seed. Monero's checksum
        // names one of the first 24 words by position, so reordering them
        // only fails when the required word differs from the one stored at
        // the end — with replacements in the draw, a random seed reordered
        // this way is sometimes simply a different valid seed. "abbey" is
        // in the English list and not in this vector, so no data word can
        // ever be the required one.
        let mut words: Vec<&str> = VECTOR_WORDS.split_whitespace().collect();
        assert_eq!(words.len(), 25);
        assert!(!words[..24].contains(&"abbey"));
        words[24] = "abbey";
        assert!(Keys::from_seed_words(&words.join(" ")).is_err());
    }

    /// A block with a non-miner transaction must scan. Regression: the
    /// hash list was moved out of the block before `Scanner::scan`, which
    /// refuses a block whose hash count disagrees with its transactions
    /// ("more/less transactions than it should have"); only coinbase-only
    /// blocks survived that. A v1 non-miner transaction is the cheapest
    /// real repro: the scanner skips v1 payloads wholesale, so nothing
    /// else about the transaction matters.
    #[test]
    fn a_block_with_a_non_miner_transaction_scans() {
        use monero_oxide::{
            block::{Block, BlockHeader},
            transaction::{NotPruned, Timelock},
        };
        let prefix = |inputs| TransactionPrefix {
            additional_timelock: Timelock::None,
            inputs,
            outputs: vec![],
            extra: vec![],
        };
        let miner_tx = Transaction::<NotPruned>::V1 {
            prefix: prefix(vec![Input::Gen(3_824_468)]),
            signatures: vec![],
        };
        let other_tx = Transaction::<NotPruned>::V1 {
            prefix: prefix(vec![]),
            signatures: vec![],
        };
        let other_hash = other_tx.hash();
        let block = Block::new(
            BlockHeader {
                hardfork_version: 16,
                hardfork_signal: 0,
                timestamp: 1_700_000_000,
                previous: [0; 32],
                nonce: 0,
            },
            miner_tx,
            vec![other_hash],
        )
        .expect("coinbase input names the block");
        let scannable = ScannableBlock {
            block,
            transactions: vec![Transaction::from(other_tx)],
            output_index_for_first_ringct_output: Some(0),
        };
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            3_824_468,
        );
        assert_eq!(scan_block(&mut w, scannable, 3_824_468), Ok((0, 0)));
    }

    /// Rows written before fees were kept carry the fee inside `amount`.
    /// Once the chain says what the fee was, the repair subtracts it and
    /// leaves rows that are already right — or not mined yet — alone.
    #[test]
    fn old_outgoing_amounts_lose_their_fee_once_it_is_known() {
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            1_000,
        );
        let row = |kind, height, amount, tx_hash, fee| HistoryEntry {
            kind,
            height,
            amount,
            tx_hash,
            label: String::new(),
            subaddress: None,
            time: 0,
            fee,
            hex: None,
            note: None,
        };
        w.history
            .push(row(EntryKind::Out, 1_001, 1_000, [1; 32], None));
        w.history
            .push(row(EntryKind::Out, 1_002, 2_000, [2; 32], Some(5)));
        w.history
            .push(row(EntryKind::In, 1_003, 3_000, [3; 32], None));
        // A pending send has no block yet, so no fee to fetch.
        w.history.push(row(EntryKind::Out, 0, 4_000, [4; 32], None));

        assert_eq!(w.outgoing_needing_fee(8), vec![[1; 32]]);
        assert_eq!(w.apply_fees(&[([1; 32], 40)]), 1);
        assert_eq!(w.history[0].amount, 960, "the fee is no longer an amount");
        assert_eq!(w.history[0].fee, Some(40));
        assert_eq!(w.history[1].amount, 2_000, "already corrected");
        assert_eq!(w.history[2].amount, 3_000, "incoming untouched");
        assert_eq!(w.history[3].amount, 4_000, "pending untouched");
        assert_eq!(w.apply_fees(&[([1; 32], 40)]), 0, "repair is idempotent");
    }

    /// An old row named the transaction that funded the spent output. The
    /// funding output must predate the row's block; a spending transaction's
    /// own change does not, so a correct row is never mistaken for one.
    #[test]
    fn an_older_funding_transaction_marks_a_legacy_outgoing_row() {
        let funded = [([1; 32], 100), ([2; 32], 150)];
        assert!(funded_before(funded.into_iter(), [1; 32], 160));
        assert!(
            !funded_before(funded.into_iter(), [1; 32], 100),
            "the funding block is not earlier"
        );
        assert!(
            !funded_before(funded.into_iter(), [9; 32], 160),
            "not one of our outputs"
        );
    }

    /// Once two old per-input rows are rewritten to the same spending
    /// transaction, they are one payment and must not be shown twice.
    #[test]
    fn duplicate_outgoing_rows_for_one_spend_collapse() {
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            1_000,
        );
        let row = |kind, height, amount, tx_hash| HistoryEntry {
            kind,
            height,
            amount,
            tx_hash,
            label: "spent".to_string(),
            subaddress: None,
            time: 0,
            fee: Some(5),
            hex: None,
            note: None,
        };
        w.history.push(row(EntryKind::Out, 1_001, 900, [7; 32]));
        w.history.push(row(EntryKind::Out, 1_001, 900, [7; 32]));
        w.history.push(row(EntryKind::In, 1_001, 900, [8; 32]));
        assert_eq!(w.dedupe_outgoing(), 1);
        assert_eq!(w.history.len(), 2);
        assert!(matches!(w.history[1].kind, EntryKind::In), "incoming kept");
        assert_eq!(w.dedupe_outgoing(), 0, "idempotent");
    }

    /// A transaction gets a day to reappear before it is called dropped;
    /// rows from before broadcast times were kept are old enough already.
    #[test]
    fn a_pending_row_matures_before_it_can_be_dropped() {
        let now = 1_700_000_000;
        assert!(pending_is_ripe(0, now), "no broadcast time is old");
        assert!(!pending_is_ripe(now - 60, now), "a minute is not a day");
        assert!(
            pending_is_ripe(now - PENDING_GRACE, now),
            "the grace period is enough"
        );
        assert!(!pending_is_ripe(now + 60, now), "a clock skew is not age");
    }

    /// Deleting a pending send is only safe while nobody has taken its
    /// coins: an input spent in a block (1) or in a pool (2) means the
    /// money left, so the row has to stay.
    #[test]
    fn a_send_is_only_dropped_while_its_coins_are_unspent() {
        let images = [[1; 32], [2; 32]];
        assert_eq!(
            dropped_images(&images, &[0, 0]),
            Some(images.to_vec()),
            "nothing spent: nothing paid"
        );
        assert_eq!(dropped_images(&images, &[0, 1]), None, "mined spend");
        assert_eq!(dropped_images(&images, &[2, 0]), None, "pool spend");
        assert_eq!(dropped_images(&images, &[9]), None, "unknown status");
    }

    /// A pending row is either completed with the chain's height or
    /// removed; an incoming row with the same hash is never touched.
    #[test]
    fn settlement_confirms_or_removes_only_the_pending_send() {
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            1_000,
        );
        let row = |kind, height, tx_hash| HistoryEntry {
            kind,
            height,
            amount: 900,
            tx_hash,
            label: "spent".to_string(),
            subaddress: None,
            time: 1_700_000_000,
            fee: Some(5),
            hex: None,
            note: None,
        };
        w.history.push(row(EntryKind::Out, 0, [1; 32]));
        w.history.push(row(EntryKind::Out, 0, [2; 32]));
        w.history.push(row(EntryKind::In, 1_000, [1; 32]));

        assert_eq!(
            w.settle_pending(&[([1; 32], PendingOutcome::Mined(1_234))]),
            1
        );
        assert_eq!(w.history[0].height, 1_234);
        assert_eq!(w.history[0].time, 0, "the block must date it");
        assert_eq!(w.history[2].height, 1_000, "incoming untouched");

        assert_eq!(
            w.settle_pending(&[([2; 32], PendingOutcome::Dropped { unlock: vec![] })]),
            1
        );
        assert!(!w
            .history
            .iter()
            .any(|h| h.kind == EntryKind::Out && h.tx_hash == [2; 32]));
        assert_eq!(w.history.len(), 2, "the confirmed and incoming rows stay");
    }

    /// A pending send has no block: its broadcast time must not leak into
    /// the CSV as if the transaction had been mined.
    #[test]
    fn csv_leaves_a_pending_sends_time_blank() {
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            1_000,
        );
        w.history.push(HistoryEntry {
            kind: EntryKind::Out,
            height: 0,
            amount: 900,
            tx_hash: [1; 32],
            label: "sent".to_string(),
            subaddress: None,
            time: 1_700_000_000,
            fee: Some(5),
            hex: None,
            note: None,
        });
        let csv = export_csv(&w);
        let row = csv.lines().nth(1).expect("one row");
        let fields: Vec<&str> = row.split(',').collect();
        assert_eq!(fields[3], "", "no height");
        assert_eq!(fields[4], "", "no block time");
    }

    /// `get_outs.bin` and `get_output_distribution.bin` must encode the
    /// `amount`/`amounts` fields as `u64`: monerod tolerates the old
    /// `u8` tag but Cuprate's strict epee parser answers 500, which broke
    /// every send quote against the node this app can run itself.
    #[test]
    fn decoy_requests_encode_amounts_as_u64() {
        use std::future::Future;
        use std::sync::{Arc, Mutex};

        use monero_daemon_rpc::{HttpTransport, MoneroDaemon};
        use monero_wallet::interface::{
            EvaluateUnlocked, InterfaceError, ProvidesUnvalidatedDecoys,
        };

        type Requests = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

        #[derive(Clone, Default)]
        struct Capture(Requests);

        impl HttpTransport for Capture {
            fn post(
                &self,
                route: &str,
                body: Vec<u8>,
                _response_size_limit: Option<usize>,
            ) -> impl Send + Future<Output = Result<Vec<u8>, InterfaceError>> {
                async move {
                    self.0.lock().unwrap().push((route.to_string(), body));
                    if route == "json_rpc" {
                        Ok(b"{}".to_vec())
                    } else {
                        Err(InterfaceError::InternalError("captured".to_string()))
                    }
                }
            }
        }

        let capture = Capture::default();
        let rt = tokio::runtime::Runtime::new().expect("rt");
        rt.block_on(async {
            let daemon = MoneroDaemon::new(capture.clone()).await.expect("daemon");
            let _ =
                <MoneroDaemon<Capture> as ProvidesUnvalidatedDecoys>::ringct_output_distribution(
                    &daemon,
                    0..=1,
                )
                .await;
            let _ = <MoneroDaemon<Capture> as ProvidesUnvalidatedDecoys>::unlocked_ringct_outputs(
                &daemon,
                &[7],
                EvaluateUnlocked::Normal,
            )
            .await;
        });

        let requests = capture.0.lock().unwrap();
        let body = |route: &str| {
            requests
                .iter()
                .find(|(r, _)| r == route)
                .map(|(_, b)| b.clone())
                .unwrap_or_else(|| panic!("no {route} request"))
        };

        let dist = body("get_output_distribution.bin");
        let pos = dist
            .windows(7)
            .position(|w| w == b"amounts")
            .expect("amounts key");
        assert_eq!(dist[pos + 7], 5 | 0x80, "amounts must be a u64 array");
        assert_eq!(dist[pos + 8], 1 << 2, "one amount requested");
        assert_eq!(&dist[pos + 9..pos + 17], &[0u8; 8], "amount 0 as u64");

        let outs = body("get_outs.bin");
        let pos = outs
            .windows(6)
            .position(|w| w == b"amount")
            .expect("amount key");
        assert_eq!(outs[pos + 6], 5, "amount must be a u64");
        assert_eq!(&outs[pos + 7..pos + 15], &[0u8; 8], "amount 0 as u64");
    }
}
