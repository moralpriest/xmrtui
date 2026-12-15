//! Solo mining against the connected daemon.
//!
//! The daemon does the block assembly: `get_block_template` hands back
//! a template paying the coinbase to this wallet's address, the blob to
//! hash, the difficulty that template was built for, and the RandomX
//! seed for its epoch. Mining itself is hashing that blob with
//! RandomX until the digest, read as a little-endian number, drops
//! under `2^256 / difficulty`, then handing the finished
//! `blocktemplate_blob` back through `submit_block`.
//!
//! cuprated (the node `/local` runs) answers `get_block_template`
//! with a bare HTTP 500 — its handler is still a `todo!()` upstream —
//! so when that call is refused the template is built here instead,
//! from `get_miner_data` (height, previous hash, difficulty, the
//! transaction backlog) plus one header lookup for the RandomX seed.
//! The coinbase pays `reward + backlog fees` to the wallet's primary
//! address; `submit_block` is implemented on both nodes and takes
//! either template. A coinbase built here carries no transaction
//! beyond what the backlog named, which is exactly the block a
//! daemon-built template would carry for the same inputs.
//!
//! The nonce lives at the same offset in both blobs: the header is
//! major, minor, timestamp (varint-encoded), previous hash (32 bytes)
//! and then the 4-byte nonce, and the hashing blob is that header
//! followed by the merkle root and the transaction count. The template
//! blob opens with the identical header, so a nonce found in one
//! stamps straight into the other; the daemon is also told
//! `reserved_offset`, where `reserve_size` bytes were left free in the
//! coinbase `extra` for the miner's own nonce space, should the search
//! ever need more than the header's 32 bits.
//!
//! Hashing runs on plain OS threads, one RandomX VM per thread over a
//! dataset built from the seed cache. The dataset is the 2 GiB that
//! makes RandomX fast; the cache alone (256 MiB) would still be
//! correct, just slower, and building the dataset costs ~1 s of
//! hashing the cache. RandomX is already in the tree through the local
//! Cuprate node, so this adds no new C++ dependency.
//!
//! A public or otherwise untrusted node can refuse or ignore mining
//! RPCs; against one this simply reports the refusal and every worker
//! stops. Against a local node (the one `/local` runs, or any
//! `monerod --restricted-rpc` exception aside) it does the real thing.

use std::{
    cmp::Ordering,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering},
        Arc,
    },
    time::Duration,
};

use monero_oxide::{
    block::{Block, BlockHeader},
    ed25519::CompressedPoint,
    transaction::{Input, NotPruned, Output, Timelock, Transaction, TransactionPrefix},
};
use randomx_rs::{RandomXCache, RandomXDataset, RandomXFlag, RandomXVM};

/// Bytes to ask the daemon to leave free in the coinbase `extra`, for
/// the miner's nonce space. 60 matches what every other miner asks;
/// the search below only needs the header nonce, but the reservation
/// costs nothing and keeps the door open to an extra-nonce search.
pub const RESERVE_SIZE: u64 = 60;

/// Offset of the nonce inside the hashing blob: 1 (major) + 1 (minor)
/// plus the timestamp varint plus 32 (previous hash). The timestamp
/// varint is 5 bytes at any current height-time, which puts the nonce
/// at 39; a timestamp past 2^35 would push it to 40, so always derive it.
pub const NONCE_OFFSET: usize = 39;

/// The nonce is a header `u32`, little-endian.
const NONCE_LEN: usize = 4;

/// How long one template call may take before it counts as refused.
const RPC_TIMEOUT: Duration = Duration::from_secs(20);

/// A mined template: enough to search on, and to submit when one hits.
#[derive(Clone, Debug)]
pub struct Template {
    /// The finished block to submit, header nonce still zero.
    pub template_blob: Vec<u8>,
    /// The header-only blob to hash (header + merkle root + tx count).
    pub hashing_blob: Vec<u8>,
    /// `2^256 / difficulty` as a little-endian threshold.
    pub target: [u8; 32],
    /// Wide difficulty: `(difficulty_top64 << 64) | difficulty`.
    pub difficulty: u128,
    /// Height this template mines.
    pub height: u64,
    /// RandomX seed (a block hash) for this height's epoch.
    pub seed_hash: [u8; 32],
    /// Height whose hash is the seed (`seed_height` from the daemon):
    /// the epoch boundary that decides which dataset applies.
    pub seed_height: u64,
    /// Hash of the block this template builds on.
    pub prev_hash: [u8; 32],
    /// Where the daemon left `reserve_size` bytes free in the coinbase
    /// `extra` — shown on the pane, not searched by the header nonce.
    pub reserved_offset: u64,
    /// Block reward in pico XMR.
    pub expected_reward: u64,
}

impl Template {
    /// Offset of the 4-byte nonce in both blobs.
    pub fn nonce_offset(&self) -> usize {
        nonce_offset(&self.hashing_blob)
    }

    /// The template blob with `nonce` stamped into its header.
    pub fn blob_with_nonce(&self, nonce: u32) -> Vec<u8> {
        let mut blob = self.template_blob.clone();
        let at = nonce_offset(&blob);
        blob[at..at + NONCE_LEN].copy_from_slice(&nonce.to_le_bytes());
        blob
    }
}

/// Where the header nonce sits: after major, minor, the timestamp
/// varint and the 32-byte previous hash. Derivation, not a constant —
/// the timestamp varint grows by a byte every time the epoch passes
/// another power of 128.
pub fn nonce_offset(blob: &[u8]) -> usize {
    let mut at = 0;
    // major, minor
    at += 1;
    at += 1;
    // timestamp varint, 7 bits per byte, high bit set to continue
    while at < blob.len() && blob[at] & 0x80 != 0 {
        at += 1;
    }
    at += 1; // the last (or only) varint byte
    at + 32 // previous hash
}

/// The PoW target for `difficulty`: `(2^256 - 1) / difficulty`,
/// little-endian. A digest at or under this number is a solution.
pub fn target_for_difficulty(difficulty: u128) -> [u8; 32] {
    if difficulty == 0 {
        return [0xff; 32];
    }
    // 2^256 - 1, as big-endian u256 ÷ u128.
    let num = [0xffu8; 32];
    let mut out = [0u8; 32];
    // Long division, most significant byte first.
    let mut rem: u128 = 0;
    for (i, &byte) in num.iter().enumerate().rev() {
        let cur = (rem << 8) | u128::from(byte);
        out[i] = (cur / difficulty) as u8;
        rem = cur % difficulty;
    }
    out
}

/// Is `hash` (a RandomX digest) a solution at `difficulty`?
pub fn meets_target(hash: &[u8; 32], difficulty: u128) -> bool {
    // Compare as little-endian numbers: reverse both, then compare as
    // big-endian. `difficulty == 0` means every digest passes.
    if difficulty == 0 {
        return true;
    }
    let target = target_for_difficulty(difficulty);
    hash_le_cmp(hash, &target) != Ordering::Greater
}

fn hash_le_cmp(a: &[u8; 32], b: &[u8; 32]) -> Ordering {
    for i in (0..32).rev() {
        match a[i].cmp(&b[i]) {
            Ordering::Equal => continue,
            ord => return ord,
        }
    }
    Ordering::Equal
}

/// Ask `daemon_url` for a template paying `wallet_address`.
///
/// cuprated refuses this call outright (its handler is a `todo!()`),
/// so a refusal falls back to a locally built template — see
/// [`build_template_local`]. monerod answers the call and the
/// daemon-built template is used unchanged.
pub async fn fetch_template(daemon_url: &str, wallet_address: &str) -> Result<Template, String> {
    match fetch_template_remote(daemon_url, wallet_address).await {
        Ok(t) => Ok(t),
        Err(primary) => match build_template_local(daemon_url, wallet_address).await {
            Ok(t) => Ok(t),
            Err(fallback) => Err(format!("{primary}; local template: {fallback}")),
        },
    }
}

async fn fetch_template_remote(daemon_url: &str, wallet_address: &str) -> Result<Template, String> {
    let url = crate::tor::dial(daemon_url).await?;
    let url = format!("{}/json_rpc", url.trim_end_matches('/'));
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": "0",
        "method": "get_block_template",
        "params": {
            "wallet_address": wallet_address,
            "reserve_size": RESERVE_SIZE,
        },
    });
    let res = post_json(&url, &body, "get_block_template").await?;
    parse_template(&res.to_string())
}

/// One `/json_rpc` call against the daemon at `daemon_url`.
async fn rpc_call(
    daemon_url: &str,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let url = crate::tor::dial(daemon_url).await?;
    let url = format!("{}/json_rpc", url.trim_end_matches('/'));
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": "0",
        "method": method,
        "params": params,
    });
    let res = post_json(&url, &body, method).await?;
    if let Some(e) = res.get("error") {
        return Err(format!("{method}: {e}"));
    }
    res.get("result")
        .cloned()
        .ok_or_else(|| format!("{method}: no result"))
}

/// The RandomX seed height for a block at `height`: the last epoch
/// boundary at least 64 blocks back (`(height - 65) & !2047`).
pub fn seed_height_for(height: u64) -> u64 {
    if height <= 2048 + 64 {
        0
    } else {
        (height - 64 - 1) & !(2048 - 1)
    }
}

/// Base reward for a block whose predecessors already generated
/// `already_generated` coins, at the 2-minute target: the tail
/// emission floor of 0.6 XMR once the geometric part runs out.
pub fn base_reward(already_generated: u64) -> u64 {
    let emission_speed_factor = 20 - (2 - 1);
    ((u64::MAX - already_generated) >> emission_speed_factor).max(3 * 10u64.pow(11) * 2)
}

/// Decompose `amount` into Monero's decimal chunks (1, 10, 100, …),
/// the output amounts a coinbase pays. 0.6 XMR is one output; larger
/// rewards split. Every chunk is non-zero or the list is just `[0]`.
pub fn decompose(amount: u64) -> Vec<u64> {
    if amount == 0 {
        return vec![0];
    }
    let mut out = Vec::new();
    let mut n = amount;
    let mut place = 1u64;
    while n > 0 {
        let digit = n % 10;
        if digit != 0 {
            out.push(digit * place);
        }
        n /= 10;
        place *= 10;
    }
    out
}

/// The coinbase prefix paying `total` to `spend_key` at `height`,
/// with the miner's tx public key in `extra` (tag `0x01` + 32 bytes).
/// Returns the prefix and where its `extra` sits in the serialized
/// transaction (past the length varint), which the pane reports as
/// the reserved offset.
fn coinbase_prefix(
    height: u64,
    total: u64,
    spend_key: [u8; 32],
    miner_key: [u8; 32],
) -> (TransactionPrefix, u64) {
    let mut extra = Vec::with_capacity(33);
    extra.push(0x01);
    extra.extend_from_slice(&miner_key);
    let prefix = TransactionPrefix {
        additional_timelock: Timelock::Block((height + 60) as usize),
        inputs: vec![Input::Gen(height as usize)],
        outputs: decompose(total)
            .into_iter()
            .map(|amount| Output {
                amount: Some(amount),
                key: CompressedPoint::from(spend_key),
                view_tag: None,
            })
            .collect(),
        extra,
    };
    // Serialized coinbase: version varint, then the prefix, then (for
    // a V2 with no proofs) a trailing RCT-type byte — so the length
    // alone cannot say where `extra` starts. Locate it by content:
    // the tag byte followed by the miner key, at the tail.
    let probe: Transaction<NotPruned> = Transaction::V2 {
        prefix: prefix.clone(),
        proofs: None,
    };
    let bytes = probe.serialize();
    let needle: Vec<u8> = std::iter::once(0x01).chain(miner_key).collect();
    let extra_at = bytes
        .windows(needle.len())
        .rposition(|w| w == needle.as_slice())
        .expect("extra is in the serialized coinbase");
    (prefix, extra_at as u64)
}

/// One backlog entry as `get_miner_data` offers it: a transaction
/// hash, its fee, and its weight.
struct BacklogTx {
    hash: [u8; 32],
    fee: u64,
    weight: u64,
}

/// Fit backlog transactions into a block of at most `median_weight`
/// (plus the coinbase's own weight): at or under the median the full
/// base reward is payable, and a block two times the median pays
/// nothing. Greedy in daemon order — the backlog is already sorted
/// by fee density, and anything that does not fit is simply left
/// for the next block.
fn fit_backlog(
    backlog: &[BacklogTx],
    median_weight: u64,
    coinbase_weight: u64,
) -> (Vec<[u8; 32]>, u64) {
    let mut hashes = Vec::new();
    let mut fees: u64 = 0;
    let mut weight = coinbase_weight;
    for tx in backlog {
        if weight.saturating_add(tx.weight) > median_weight.max(coinbase_weight) {
            continue;
        }
        weight += tx.weight;
        fees = fees.saturating_add(tx.fee);
        hashes.push(tx.hash);
    }
    (hashes, fees)
}

/// Assemble a template from already-fetched pieces. Pure, so the
/// coinbase shape is testable without a node. `seed_hash` is the
/// hash of `seed_height_for(height)`.
#[allow(clippy::too_many_arguments)]
fn assemble_template(
    major: u8,
    height: u64,
    prev_hash: [u8; 32],
    spend_key: [u8; 32],
    miner_key: [u8; 32],
    reward: u64,
    backlog: &[BacklogTx],
    median_weight: u64,
    difficulty: u128,
    seed_hash: [u8; 32],
    timestamp: u64,
) -> Result<Template, String> {
    // The coinbase weight depends on the transaction list, which
    // depends on the weight budget — iterate twice: once with no
    // backlog fees (an upper bound on the coinbase size is the same
    // shape), once with the real total.
    let (probe_prefix, _) = coinbase_prefix(height, reward, spend_key, miner_key);
    let probe: Transaction<NotPruned> = Transaction::V2 {
        prefix: probe_prefix,
        proofs: None,
    };
    let coinbase_weight = probe.serialize().len() as u64;
    let (tx_hashes, fees) = fit_backlog(backlog, median_weight, coinbase_weight);
    let total = reward.saturating_add(fees);
    let (prefix, reserved_offset) = coinbase_prefix(height, total, spend_key, miner_key);
    let coinbase = Transaction::V2 {
        prefix,
        proofs: None,
    };
    let block = Block::new(
        BlockHeader {
            hardfork_version: major,
            hardfork_signal: major,
            timestamp,
            previous: prev_hash,
            nonce: 0,
        },
        coinbase,
        tx_hashes,
    )
    .ok_or("local template: coinbase input is not a generate input")?;
    // The block must re-read as the bytes we searched on.
    let template_blob = block.serialize();
    let reread = Block::read(&mut template_blob.as_slice())
        .map_err(|e| format!("local template: block does not re-read: {e}"))?;
    let hashing_blob = reread.serialize_pow_hash();
    Ok(Template {
        target: target_for_difficulty(difficulty),
        template_blob,
        hashing_blob,
        difficulty,
        height,
        seed_hash,
        seed_height: seed_height_for(height),
        prev_hash,
        reserved_offset,
        expected_reward: reward,
    })
}

/// Build a template locally for daemons that refuse
/// `get_block_template` (cuprated's handler is a `todo!()`).
///
/// `get_miner_data` names the height, previous hash, next difficulty
/// and the transaction backlog with each transaction's fee; the seed
/// is the hash of `seed_height_for(height)`, fetched by height. The
/// coinbase pays reward + included backlog fees to `wallet_address`.
pub async fn build_template_local(
    daemon_url: &str,
    wallet_address: &str,
) -> Result<Template, String> {
    // Any network suffices to read the keys: the address string
    // already proved its checksum, and the spend key is what the
    // coinbase pays. The network only gates `from_str`'s check.
    let parsed = monero_address::MoneroAddress::from_str_with_unchecked_network(wallet_address)
        .map_err(|e| format!("miner address: {e}"))?;
    let spend_key = parsed.spend().compress().to_bytes();
    // A fresh miner tx key per template: it is the coinbase
    // commitment's randomness in disguise, and reusing it across
    // templates would link them. Random bytes are fine — the key is
    // never spent from.
    let miner_key: [u8; 32] = {
        use rand_core::{OsRng, RngCore as _};
        let mut k = [0u8; 32];
        OsRng.fill_bytes(&mut k);
        k
    };
    let data = rpc_call(daemon_url, "get_miner_data", serde_json::json!([])).await?;
    let height = data["height"].as_u64().ok_or("get_miner_data: no height")?;
    let major = data["major_version"].as_u64().unwrap_or(16) as u8;
    let already = data["already_generated_coins"].as_u64().unwrap_or(u64::MAX);
    let difficulty = parse_wide_hex(data["difficulty"].as_str().unwrap_or(""))
        .unwrap_or(data["difficulty"].as_u64().unwrap_or(0) as u128);
    let prev_hash = parse_hash32(data["prev_id"].as_str().unwrap_or(""), "prev_id")?;
    let median_weight = data["median_weight"].as_u64().unwrap_or(300_000);
    let mut backlog: Vec<BacklogTx> = Vec::new();
    if let Some(entries) = data["tx_backlog"].as_array() {
        for entry in entries {
            if let Ok(hash) = parse_hash32(entry["id"].as_str().unwrap_or(""), "tx_backlog id") {
                backlog.push(BacklogTx {
                    hash,
                    fee: entry["fee"].as_u64().unwrap_or(0),
                    weight: entry["weight"].as_u64().unwrap_or(0),
                });
            }
        }
    }
    let reward = base_reward(already);
    let seed_height = seed_height_for(height);
    let seed_hash = if seed_height == height {
        prev_hash
    } else {
        let header = rpc_call(
            daemon_url,
            "get_block_header_by_height",
            serde_json::json!({ "height": seed_height }),
        )
        .await?;
        parse_hash32(
            header["block_header"]["hash"].as_str().unwrap_or(""),
            "seed hash",
        )?
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    assemble_template(
        major,
        height,
        prev_hash,
        spend_key,
        miner_key,
        reward,
        &backlog,
        median_weight,
        difficulty,
        seed_hash,
        now,
    )
}

fn parse_hash32(s: &str, what: &str) -> Result<[u8; 32], String> {
    let bytes = hex::decode(s).map_err(|e| format!("{what}: bad hex: {e}"))?;
    let mut out = [0u8; 32];
    if bytes.len() != 32 {
        return Err(format!("{what}: {} bytes, want 32", bytes.len()));
    }
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn parse_wide_hex(s: &str) -> Option<u128> {
    let hexpart = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X"))?;
    u128::from_str_radix(hexpart, 16).ok()
}

/// Read one `get_block_template` result. Kept apart from the request so
/// the shape of the reply is testable without a node running.
pub fn parse_template(body: &str) -> Result<Template, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("get_block_template: {e}"))?;
    if let Some(e) = v.get("error") {
        return Err(format!("get_block_template: {e}"));
    }
    let result = v
        .get("result")
        .ok_or_else(|| "get_block_template: no result".to_string())?;
    if result["status"].as_str() != Some("OK") {
        return Err(format!(
            "get_block_template: {}",
            result["status"].as_str().unwrap_or("?")
        ));
    }
    let hex = |key: &str| -> Result<Vec<u8>, String> {
        let s = result[key]
            .as_str()
            .ok_or_else(|| format!("get_block_template: no {key}"))?;
        hex::decode(s).map_err(|e| format!("get_block_template: bad {key} hex: {e}"))
    };
    let hashing_blob = hex("blockhashing_blob")?;
    let template_blob = hex("blocktemplate_blob")?;
    if hashing_blob.len() < NONCE_OFFSET + NONCE_LEN {
        return Err("get_block_template: hashing blob too short".to_string());
    }
    let seed_bytes = hex("seed_hash")?;
    let mut seed_hash = [0u8; 32];
    if seed_bytes.len() != 32 {
        return Err("get_block_template: bad seed_hash".to_string());
    }
    seed_hash.copy_from_slice(&seed_bytes);
    let mut prev_hash = [0u8; 32];
    if let Ok(prev) = hex("prev_hash") {
        if prev.len() == 32 {
            prev_hash.copy_from_slice(&prev);
        }
    }
    let difficulty = wide_difficulty(result);
    Ok(Template {
        target: target_for_difficulty(difficulty),
        template_blob,
        hashing_blob,
        difficulty,
        height: result["height"].as_u64().unwrap_or(0),
        seed_hash,
        seed_height: result["seed_height"].as_u64().unwrap_or(0),
        prev_hash,
        reserved_offset: result["reserved_offset"].as_u64().unwrap_or(0),
        expected_reward: result["expected_reward"].as_u64().unwrap_or(0),
    })
}

/// `(difficulty_top64 << 64) | difficulty`, or the wide hex string,
/// whichever the node sent. monerod sends both; cuprated does too.
fn wide_difficulty(result: &serde_json::Value) -> u128 {
    let wide = result["wide_difficulty"].as_str().unwrap_or("");
    if let Some(hex) = wide.strip_prefix("0x").or_else(|| wide.strip_prefix("0X")) {
        if let Ok(n) = u128::from_str_radix(hex, 16) {
            return n;
        }
    }
    let low = result["difficulty"].as_u64().unwrap_or(0) as u128;
    let high = result["difficulty_top64"].as_u64().unwrap_or(0) as u128;
    (high << 64) | low
}

/// Hand a finished block to the daemon. `Ok(block_id_hex)` on acceptance.
pub async fn submit_block(daemon_url: &str, template_blob: &[u8]) -> Result<String, String> {
    let url = crate::tor::dial(daemon_url).await?;
    let url = format!("{}/json_rpc", url.trim_end_matches('/'));
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": "0",
        "method": "submit_block",
        "params": [hex::encode(template_blob)],
    });
    let res = post_json(&url, &body, "submit_block").await?;
    if let Some(e) = res.get("error") {
        return Err(format!("submit_block: {e}"));
    }
    Ok(res
        .pointer("/result/block_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string())
}

async fn post_json(
    url: &str,
    body: &serde_json::Value,
    what: &str,
) -> Result<serde_json::Value, String> {
    // A daemon URL here is already loopback-bridged (`tor::dial` ran
    // first) or loopback, so going through the proxy helper is a no-op
    // for it — but a clearnet daemon with Tor `only` must fail closed
    // here too, not just at dial time.
    let client = crate::tor::proxy_builder_result(crate::tor::client_builder())?
        .build()
        .map_err(|e| format!("{what}: {e}"))?;
    let resp = client
        .post(url)
        .timeout(RPC_TIMEOUT)
        .json(body)
        .send()
        .await
        .map_err(|e| format!("{what}: {e}"))?;
    let status = resp.status();
    let bytes = resp.bytes().await.map_err(|e| format!("{what}: {e}"))?;
    if !status.is_success() {
        // Daemons answer refusals with plain text or an empty body
        // (cuprated's bare HTTP 500) — keep the status and a snippet
        // of the body so the pane/debug line says what actually
        // happened instead of a generic reqwest string.
        let snippet: String = String::from_utf8_lossy(&bytes).chars().take(200).collect();
        let snippet = snippet.trim();
        return Err(if snippet.is_empty() {
            format!("{what}: HTTP {status} (empty body)")
        } else {
            format!("{what}: HTTP {status}: {snippet}")
        });
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("{what}: {e}"))
}

/// A solution found by a worker: the nonce that produced it.
#[derive(Clone, Debug)]
pub struct Found {
    pub template: Template,
    pub nonce: u32,
}

/// Shared control for a mining run: stop flag, one-shot solution slot,
/// and the hashrate counters the pane reads.
pub struct Control {
    stop: AtomicBool,
    found: std::sync::Mutex<Option<Found>>,
    error: std::sync::Mutex<Option<String>>,
    hashes: AtomicU64,
    /// Hashes counted at the last counter read, for the rate average.
    counted: AtomicU64,
}

impl Default for Control {
    fn default() -> Self {
        Self::new()
    }
}

impl Control {
    pub fn new() -> Self {
        Self {
            stop: AtomicBool::new(false),
            found: std::sync::Mutex::new(None),
            error: std::sync::Mutex::new(None),
            hashes: AtomicU64::new(0),
            counted: AtomicU64::new(0),
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, AtomicOrdering::Relaxed);
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(AtomicOrdering::Relaxed)
    }

    fn report_found(&self, found: Found) {
        let mut slot = self.found.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(found);
        }
        self.stop.store(true, AtomicOrdering::Relaxed);
    }

    /// Record a worker failure for the pane (and the run's own error
    /// line). First failure wins; later ones add no information.
    pub fn report_error(&self, msg: String) {
        let mut slot = self.error.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(msg);
        }
    }

    /// The first worker failure reported, if any.
    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The solution, once a worker has reported one.
    pub fn take_found(&self) -> Option<Found> {
        self.found.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn add_hashes(&self, n: u64) {
        self.hashes.fetch_add(n, AtomicOrdering::Relaxed);
    }

    /// Total hashes tried since the run started.
    pub fn hashes(&self) -> u64 {
        self.hashes.load(AtomicOrdering::Relaxed)
    }

    /// Hashes tried since the previous call: the pane differences two
    /// calls (or reads `hashes` itself) for its H/s figure.
    pub fn hashes_since_last_read(&self) -> u64 {
        let now = self.hashes.load(AtomicOrdering::Relaxed);
        let prev = self.counted.swap(now, AtomicOrdering::Relaxed);
        now.saturating_sub(prev)
    }
}

/// One mining thread's search over a slice of the nonce space.
///
/// `start` is the first nonce this thread tries; it strides by
/// `stride` (the thread count) so the threads tile the space without
/// overlap. Runs until the shared stop flag is set (a solution found,
/// the template went stale in the caller's eyes, or the run was
/// stopped) or the 32-bit space wraps. Returns nothing: a solution is
/// reported through `control`.
pub fn search(template: &Template, control: &Arc<Control>, start: u32, stride: u32) {
    let flags = RandomXFlag::get_recommended_flags();
    let cache = match RandomXCache::new(flags, &template.seed_hash) {
        Ok(c) => c,
        Err(e) => {
            control.report_error(format!("randomx cache: {e}"));
            return;
        }
    };
    let vm = match RandomXVM::new(flags, Some(cache), None) {
        Ok(v) => v,
        Err(e) => {
            control.report_error(format!("randomx vm: {e}"));
            return;
        }
    };
    search_with_vm(template, control, &vm, start, stride);
}

/// Threads for a bare `/miner`: every core but two, because the wallet,
/// the daemon sync and the terminal still need a machine to run on.
/// At least one, always — a two-core box (or one) still mines.
pub fn default_threads() -> usize {
    cores().saturating_sub(2).max(1)
}

fn cores() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

/// The search loop over an already-built VM. Split out so a test can
/// drive it with a cache-mode VM (fast to build, same answers).
pub fn search_with_vm(
    template: &Template,
    control: &Arc<Control>,
    vm: &RandomXVM,
    start: u32,
    stride: u32,
) {
    let mut blob = template.hashing_blob.clone();
    let at = template.nonce_offset();
    if at + NONCE_LEN > blob.len() {
        return;
    }
    let mut nonce = start;
    let mut batch: u64 = 0;
    loop {
        if batch >= 64 {
            control.add_hashes(batch);
            batch = 0;
            if control.stopped() {
                return;
            }
        }
        blob[at..at + NONCE_LEN].copy_from_slice(&nonce.to_le_bytes());
        match vm.calculate_hash(&blob) {
            Ok(out) => {
                let mut digest = [0u8; 32];
                if out.len() == 32 {
                    digest.copy_from_slice(&out);
                    if hash_le_cmp(&digest, &template.target) != Ordering::Greater {
                        control.add_hashes(batch + 1);
                        control.report_found(Found {
                            template: template.clone(),
                            nonce,
                        });
                        return;
                    }
                }
            }
            Err(e) => {
                control.report_error(format!("randomx hash: {e}"));
                return;
            }
        }
        batch += 1;
        match nonce.checked_add(stride) {
            Some(next) => nonce = next,
            None => {
                control.add_hashes(batch);
                return;
            }
        }
        // Even nonce spaces wrap; a u32 nonce space is ~4 billion
        // hashes, far past any realistic solo session at a real
        // difficulty, but never wrap silently into tried nonces.
        if nonce < start {
            control.add_hashes(batch);
            return;
        }
    }
}

/// A dataset built for one seed, kept across templates: 2 GiB is too
/// much to rebuild per block, and the seed only changes at an epoch
/// boundary (~2048 blocks), so the caller caches by seed.
///
/// `get()` rebuilds only when the seed differs. Building is the slow
/// part of a start (~1 s of cache hashing); it runs on whatever thread
/// calls it, so the TUI calls it from `spawn_blocking`, holding a clone
/// of this `Arc` per call.
pub struct DatasetCache {
    slot: std::sync::Mutex<Option<([u8; 32], RandomXDataset)>>,
}

impl Default for DatasetCache {
    fn default() -> Self {
        Self::new()
    }
}

impl DatasetCache {
    pub fn new() -> Self {
        Self {
            slot: std::sync::Mutex::new(None),
        }
    }

    /// The dataset for `seed`, building it when this cache holds a
    /// different seed (or none).
    pub fn get(&self, seed: &[u8; 32]) -> Result<RandomXDataset, String> {
        {
            let slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((s, ds)) = &*slot {
                if s == seed {
                    return Ok(ds.clone());
                }
            }
        }
        let (ds, _flags) = dataset_for(seed)?;
        *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((*seed, ds.clone()));
        Ok(ds)
    }
}

/// Build the 2 GiB dataset for `seed` once, share it across workers.
/// This is the slow part of a start (~1 s of cache hashing); the
/// caller runs it off the event loop and caches by seed, so an epoch
/// change is the only time it runs again.
/// The flags a full-mem VM needs: the recommended set does *not*
/// include `FLAG_FULL_MEM`, and a VM built for the dataset without it
/// is refused outright.
pub fn full_mem_flags() -> RandomXFlag {
    RandomXFlag::get_recommended_flags() | RandomXFlag::FLAG_FULL_MEM
}

pub fn dataset_for(seed: &[u8; 32]) -> Result<(RandomXDataset, RandomXFlag), String> {
    let flags = full_mem_flags();
    let cache =
        RandomXCache::new(flags, seed.as_slice()).map_err(|e| format!("randomx cache: {e}"))?;
    let dataset =
        RandomXDataset::new(flags, cache, 0).map_err(|e| format!("randomx dataset: {e}"))?;
    Ok((dataset, flags))
}

/// Spawn one worker thread per nonce stream, searching `template`
/// until `control` says stop. The caller joins the handles (or drops
/// them after stopping) — mining threads are plain OS threads because
/// RandomX hashing must not sit on the async runtime. With `None` for
/// the dataset each thread builds its own cache-mode VM (correct,
/// slower); with `Some` they share the full-mem dataset.
pub fn spawn_workers(
    template: Template,
    control: Arc<Control>,
    threads: usize,
    dataset: Option<RandomXDataset>,
) -> Vec<std::thread::JoinHandle<()>> {
    let mut handles = Vec::with_capacity(threads);
    for i in 0..threads {
        let template = template.clone();
        let control = Arc::clone(&control);
        let dataset = dataset.clone();
        let start = i as u32;
        let stride = threads as u32;
        let handle = std::thread::spawn(move || {
            let flags = if dataset.is_some() {
                full_mem_flags()
            } else {
                RandomXFlag::get_recommended_flags()
            };
            let vm = match dataset {
                Some(ds) => match RandomXVM::new(flags, None, Some(ds)) {
                    Ok(v) => v,
                    Err(e) => {
                        control.report_error(format!("randomx vm: {e}"));
                        return;
                    }
                },
                None => {
                    let cache = match RandomXCache::new(flags, &template.seed_hash) {
                        Ok(c) => c,
                        Err(e) => {
                            control.report_error(format!("randomx cache: {e}"));
                            return;
                        }
                    };
                    match RandomXVM::new(flags, Some(cache), None) {
                        Ok(v) => v,
                        Err(e) => {
                            control.report_error(format!("randomx vm: {e}"));
                            return;
                        }
                    }
                }
            };
            search_with_vm(&template, &control, &vm, start, stride);
        });
        handles.push(handle);
    }
    handles
}

// --- Stratum pool mining (P2Pool / MoneroOcean / SupportXMR / etc.) --------

/// A work unit pushed by a Monero Stratum pool (`login` or `job` notification).
#[derive(Clone, Debug)]
pub struct StratumJob {
    pub job_id: String,
    /// Hashing blob with the 4-byte nonce at bytes `39..43`.
    pub blob: Vec<u8>,
    /// 256-bit little-endian target (a hash <= target is a valid share).
    pub target: [u8; 32],
    /// RandomX seed hash for this job.
    pub seed_hash: [u8; 32],
    pub height: u64,
    pub difficulty: u128,
}

/// A winning share ready to submit over Stratum.
#[derive(Clone, Debug)]
pub struct StratumShare {
    pub job_id: String,
    /// 4-byte little-endian nonce as 8 hex chars.
    pub nonce_hex: String,
    /// 32-byte RandomX hash as 64 hex chars.
    pub result_hex: String,
}

/// Decode a compact Monero Stratum hex target (4-byte LE or 8-byte LE) into a
/// full 256-bit little-endian target and its approximate difficulty.
pub fn decode_stratum_target(hex_str: &str) -> Result<([u8; 32], u128), String> {
    let bytes = hex::decode(hex_str.trim()).map_err(|e| format!("stratum target hex: {e}"))?;
    let mut target = [0u8; 32];
    match bytes.len() {
        4 => {
            let v = u32::from_le_bytes(bytes.try_into().unwrap());
            if v == 0 {
                return Err("stratum target is zero".to_string());
            }
            // Place 4-byte compact target in the most-significant 32 bits (LE).
            target[28..32].copy_from_slice(&v.to_le_bytes());
            let diff = (u32::MAX as u128) / (v as u128);
            Ok((target, diff.max(1)))
        }
        8 => {
            let v = u64::from_le_bytes(bytes.try_into().unwrap());
            if v == 0 {
                return Err("stratum target is zero".to_string());
            }
            target[24..32].copy_from_slice(&v.to_le_bytes());
            let diff = (u64::MAX as u128) / (v as u128);
            Ok((target, diff.max(1)))
        }
        32 => {
            target.copy_from_slice(&bytes);
            let top = u64::from_le_bytes(target[24..32].try_into().unwrap());
            let diff = if top > 0 {
                (u64::MAX as u128) / (top as u128)
            } else {
                u64::MAX as u128
            };
            Ok((target, diff.max(1)))
        }
        n => Err(format!("unexpected stratum target length: {n} bytes")),
    }
}

/// Parse a Stratum `job` JSON object into a [`StratumJob`].
pub fn parse_stratum_job(v: &serde_json::Value) -> Result<StratumJob, String> {
    let job_id = v["job_id"]
        .as_str()
        .ok_or("stratum job missing job_id")?
        .to_string();
    let blob_hex = v["blob"].as_str().ok_or("stratum job missing blob")?;
    let blob = hex::decode(blob_hex).map_err(|e| format!("stratum blob hex: {e}"))?;
    if blob.len() < 43 {
        return Err(format!("stratum blob too short: {} bytes", blob.len()));
    }
    let target_hex = v["target"].as_str().ok_or("stratum job missing target")?;
    let (target, difficulty) = decode_stratum_target(target_hex)?;
    let seed_hex = v["seed_hash"]
        .as_str()
        .ok_or("stratum job missing seed_hash")?;
    let seed_bytes = hex::decode(seed_hex).map_err(|e| format!("stratum seed_hash hex: {e}"))?;
    let seed_hash: [u8; 32] = seed_bytes
        .try_into()
        .map_err(|_| "stratum seed_hash was not 32 bytes".to_string())?;
    let height = v["height"].as_u64().unwrap_or(0);
    Ok(StratumJob {
        job_id,
        blob,
        target,
        seed_hash,
        height,
        difficulty,
    })
}

/// Compare two 256-bit little-endian integers: `hash <= target`.
fn hash_le_target(hash: &[u8; 32], target: &[u8; 32]) -> bool {
    for i in (0..32).rev() {
        if hash[i] < target[i] {
            return true;
        }
        if hash[i] > target[i] {
            return false;
        }
    }
    true
}

/// A live TCP JSON-RPC Stratum connection to a Monero mining pool (P2Pool,
/// MoneroOcean, SupportXMR, HashVault, etc.).
pub struct StratumClient {
    reader: tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: tokio::net::tcp::OwnedWriteHalf,
    session_id: String,
    next_id: u64,
}

impl StratumClient {
    /// Connect to `addr` (`host:port`), log in with `wallet_address`, and
    /// return the client plus the initial [`StratumJob`].
    pub async fn connect(addr: &str, wallet_address: &str) -> Result<(Self, StratumJob), String> {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};
        let stream = tokio::time::timeout(
            Duration::from_secs(10),
            tokio::net::TcpStream::connect(addr),
        )
        .await
        .map_err(|_| format!("pool connect timeout: {addr}"))?
        .map_err(|e| format!("pool connect {addr}: {e}"))?;

        let (read_half, mut writer) = stream.into_split();
        let mut reader = tokio::io::BufReader::new(read_half);

        let login = serde_json::json!({
            "id": 1,
            "jsonrpc": "2.0",
            "method": "login",
            "params": {
                "login": wallet_address,
                "pass": "x",
                "agent": concat!("xmrtui/", env!("CARGO_PKG_VERSION")),
            }
        });
        let mut line = serde_json::to_string(&login).map_err(|e| e.to_string())?;
        line.push('\n');
        writer
            .write_all(line.as_bytes())
            .await
            .map_err(|e| format!("pool login write: {e}"))?;

        let mut resp_line = String::new();
        tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut resp_line))
            .await
            .map_err(|_| "pool login response timeout".to_string())?
            .map_err(|e| format!("pool login read: {e}"))?;
        if resp_line.is_empty() {
            return Err("pool closed connection on login".to_string());
        }
        let v: serde_json::Value =
            serde_json::from_str(&resp_line).map_err(|e| format!("pool login json: {e}"))?;
        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
            return Err(format!("pool login rejected: {err}"));
        }
        let result = v.get("result").ok_or("pool login missing result")?;
        let session_id = result["id"]
            .as_str()
            .ok_or("pool login missing session id")?
            .to_string();
        let job = parse_stratum_job(&result["job"])?;
        Ok((
            Self {
                reader,
                writer,
                session_id,
                next_id: 2,
            },
            job,
        ))
    }

    /// Wait up to `timeout` for a new `job` push from the pool. Returns
    /// `Ok(None)` on timeout so the caller can poll for found shares.
    pub async fn poll_job(&mut self, timeout: Duration) -> Result<Option<StratumJob>, String> {
        use tokio::io::AsyncBufReadExt as _;
        let mut line = String::new();
        match tokio::time::timeout(timeout, self.reader.read_line(&mut line)).await {
            Err(_) => Ok(None),
            Ok(Err(e)) => Err(format!("pool read: {e}")),
            Ok(Ok(0)) => Err("pool closed connection".to_string()),
            Ok(Ok(_)) => {
                let v: serde_json::Value = match serde_json::from_str(&line) {
                    Ok(v) => v,
                    Err(_) => return Ok(None),
                };
                if v["method"].as_str() == Some("job") {
                    parse_stratum_job(&v["params"]).map(Some)
                } else {
                    Ok(None)
                }
            }
        }
    }

    /// Submit a winning share to the pool.
    pub async fn submit(&mut self, share: &StratumShare) -> Result<(), String> {
        use tokio::io::AsyncWriteExt as _;
        let id = self.next_id;
        self.next_id += 1;
        let req = serde_json::json!({
            "id": id,
            "jsonrpc": "2.0",
            "method": "submit",
            "params": {
                "id": self.session_id,
                "job_id": share.job_id,
                "nonce": share.nonce_hex,
                "result": share.result_hex,
            }
        });
        let mut line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .await
            .map_err(|e| format!("pool submit write: {e}"))?;
        Ok(())
    }
}

/// Spawn `threads` RandomX worker threads searching `job` for a valid pool
/// share. Winning shares are stored in `found_share` and stop the current
/// worker batch cleanly.
pub fn spawn_pool_workers(
    job: StratumJob,
    control: Arc<Control>,
    found_share: Arc<std::sync::Mutex<Option<StratumShare>>>,
    threads: usize,
    dataset: Option<RandomXDataset>,
) -> Vec<std::thread::JoinHandle<()>> {
    let threads = threads.max(1);
    let stride = threads as u32;
    let mut handles = Vec::with_capacity(threads);
    for idx in 0..threads {
        let job = job.clone();
        let control = Arc::clone(&control);
        let found_share = Arc::clone(&found_share);
        let dataset = dataset.clone();
        let start = idx as u32;
        let handle = std::thread::spawn(move || {
            let flags = if dataset.is_some() {
                full_mem_flags()
            } else {
                RandomXFlag::get_recommended_flags()
            };
            let vm = match dataset {
                Some(ds) => match RandomXVM::new(flags, None, Some(ds)) {
                    Ok(v) => v,
                    Err(e) => {
                        control.report_error(format!("randomx vm: {e}"));
                        return;
                    }
                },
                None => {
                    let cache = match RandomXCache::new(flags, &job.seed_hash) {
                        Ok(c) => c,
                        Err(e) => {
                            control.report_error(format!("randomx cache: {e}"));
                            return;
                        }
                    };
                    match RandomXVM::new(flags, Some(cache), None) {
                        Ok(v) => v,
                        Err(e) => {
                            control.report_error(format!("randomx vm: {e}"));
                            return;
                        }
                    }
                }
            };
            let mut blob = job.blob.clone();
            let mut nonce = start;
            let mut local_hashes: u64 = 0;
            while !control.stopped() {
                blob[39..43].copy_from_slice(&nonce.to_le_bytes());
                let hash_vec = match vm.calculate_hash(&blob) {
                    Ok(h) => h,
                    Err(e) => {
                        control.report_error(format!("randomx hash: {e}"));
                        return;
                    }
                };
                local_hashes += 1;
                if local_hashes >= 32 {
                    control
                        .hashes
                        .fetch_add(local_hashes, AtomicOrdering::Relaxed);
                    local_hashes = 0;
                }
                if hash_vec.len() == 32 {
                    let mut hash = [0u8; 32];
                    hash.copy_from_slice(&hash_vec);
                    if hash_le_target(&hash, &job.target) {
                        control
                            .hashes
                            .fetch_add(local_hashes, AtomicOrdering::Relaxed);
                        let share = StratumShare {
                            job_id: job.job_id.clone(),
                            nonce_hex: hex::encode(nonce.to_le_bytes()),
                            result_hex: hex::encode(hash),
                        };
                        let mut slot = found_share.lock().unwrap_or_else(|e| e.into_inner());
                        if slot.is_none() {
                            *slot = Some(share);
                            control.stop();
                        }
                        return;
                    }
                }
                match nonce.checked_add(stride) {
                    Some(next) => nonce = next,
                    None => break,
                }
            }
            if local_hashes > 0 {
                control
                    .hashes
                    .fetch_add(local_hashes, AtomicOrdering::Relaxed);
            }
        });
        handles.push(handle);
    }
    handles
}

#[cfg(test)]
mod tests {
    use super::*;

    // The fixture is a real `get_block_template` answer (height
    // 3,195,018), the nonce at 39 zero in both blobs.
    const HASHING: &str = "1010f4bae0b4069d648e741d85ca0e7acb4501f051b27e9b107d3cd7a3f03aa7f776089117c81a00000000e0c20372be23d356347091025c5b5e8f2abf83ab618378565cce2b703491523401";
    const TEMPLATE: &str = "1010f4bae0b4069d648e741d85ca0e7acb4501f051b27e9b107d3cd7a3f03aa7f776089117c81a0000000002c681c30101ff8a81c3010180e0a596bb11033b7eedf47baf878f3490cb20b696079c34bd017fe59b0d070e74d73ffabc4bb0e05f011decb630f3148d0163b3bd39690dde4078e4cfb69fecf020d6278a27bad10c58023c0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";

    fn fixture() -> Template {
        let body = format!(
            r#"{{"id":"0","jsonrpc":"2.0","result":{{
                "status":"OK",
                "blockhashing_blob":"{HASHING}",
                "blocktemplate_blob":"{TEMPLATE}",
                "difficulty":283305047039,
                "difficulty_top64":0,
                "expected_reward":600000000000,
                "height":3195018,
                "next_seed_hash":"",
                "prev_hash":"9d648e741d85ca0e7acb4501f051b27e9b107d3cd7a3f03aa7f776089117c81a",
                "reserved_offset":131,
                "seed_hash":"e2aa0b7b55042cd48b02e395d78fa66a29815ccc1584e38db2d1f0e8485cd44f",
                "seed_height":3194880,
                "untrusted":false,
                "wide_difficulty":"0x41f64bf3ff"
            }}}}"#
        );
        parse_template(&body).expect("fixture parses")
    }

    #[test]
    fn a_template_parses() {
        let t = fixture();
        assert_eq!(t.height, 3_195_018);
        assert_eq!(t.seed_height, 3_194_880);
        assert_eq!(t.reserved_offset, 131);
        assert_eq!(
            t.prev_hash.as_slice(),
            hex::decode("9d648e741d85ca0e7acb4501f051b27e9b107d3cd7a3f03aa7f776089117c81a")
                .expect("fixture prev_hash")
                .as_slice()
        );
        assert_eq!(t.difficulty, 0x0041_f64b_f3ff);
        assert_eq!(t.expected_reward, 600_000_000_000);
        assert_eq!(t.hashing_blob.len(), 76);
        assert_eq!(t.template_blob.len(), 193);
        assert_eq!(t.nonce_offset(), NONCE_OFFSET);
        assert_eq!(nonce_offset(&t.template_blob), NONCE_OFFSET);
        // The nonce slot is zero in both blobs, as the daemon leaves it.
        assert_eq!(&t.hashing_blob[39..43], &[0, 0, 0, 0]);
        assert_eq!(&t.template_blob[39..43], &[0, 0, 0, 0]);
    }

    #[test]
    fn the_nonce_stamps_into_the_template() {
        let t = fixture();
        let blob = t.blob_with_nonce(0x0102_0304);
        assert_eq!(&blob[39..43], &[0x04, 0x03, 0x02, 0x01]);
        // Nothing else moved.
        assert_eq!(&blob[..39], &t.template_blob[..39]);
        assert_eq!(&blob[43..], &t.template_blob[43..]);
    }

    #[test]
    fn the_target_is_two_pow_256_over_the_difficulty() {
        // Difficulty 1: every digest passes.
        assert_eq!(target_for_difficulty(1), [0xff; 32]);
        assert!(meets_target(&[0xff; 32], 1));
        // Difficulty 0 is the degenerate "no target" the daemon never
        // sends; every digest passes rather than none.
        assert!(meets_target(&[0xff; 32], 0));
        // Difficulty 2: top bit clear passes, set fails.
        let t2 = target_for_difficulty(2);
        let mut half = [0u8; 32];
        half[31] = 0x7f;
        assert!(meets_target(&half, 2));
        let mut over = [0u8; 32];
        over[31] = 0x80;
        assert!(!meets_target(&over, 2));
        let _ = t2;
        // A known pair: 2^256-1 / 283305047039.
        let target = target_for_difficulty(283_305_047_039);
        // The digest equal to the target as LE passes; one above fails.
        assert!(meets_target(&target, 283_305_047_039));
        let mut above = target;
        // Increment the little-endian number.
        let mut i = 0;
        loop {
            let (v, carry) = above[i].overflowing_add(1);
            above[i] = v;
            if !carry || i == 31 {
                break;
            }
            i += 1;
        }
        assert!(!meets_target(&above, 283_305_047_039));
    }

    /// The search itself, at difficulty 1 where the very first hash is
    /// a solution: the worker must report that nonce through the
    /// control, and the stamped block must carry it. Cache mode (no
    /// dataset) keeps this test fast; the answers are the same.
    #[test]
    fn the_search_finds_a_nonce_at_difficulty_one() {
        let mut t = fixture();
        t.difficulty = 1;
        t.target = target_for_difficulty(1);
        let control = Arc::new(Control::new());
        let flags = RandomXFlag::get_recommended_flags();
        let cache = RandomXCache::new(flags, &t.seed_hash).expect("cache");
        let vm = RandomXVM::new(flags, Some(cache), None).expect("vm");
        search_with_vm(&t, &control, &vm, 7, 1);
        let found = control.take_found().expect("a solution at difficulty 1");
        assert_eq!(found.nonce, 7);
        let blob = found.template.blob_with_nonce(found.nonce);
        assert_eq!(&blob[39..43], &7u32.to_le_bytes());
        assert!(control.hashes() >= 1);
    }

    #[test]
    fn all_but_two_cores_is_the_default() {
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        assert_eq!(default_threads(), cores.saturating_sub(2).max(1));
        assert!(default_threads() >= 1);
    }

    #[test]
    fn the_first_worker_error_wins() {
        let c = Control::new();
        assert!(c.error().is_none());
        c.report_error("randomx vm: boom".to_string());
        c.report_error("randomx hash: later".to_string());
        assert_eq!(c.error().as_deref(), Some("randomx vm: boom"));
    }

    #[test]
    fn seed_heights_and_rewards_follow_consensus() {
        assert_eq!(seed_height_for(3_195_018), 3_194_880);
        assert_eq!(seed_height_for(3_824_911), 3_823_616);
        assert_eq!(seed_height_for(2_112), 0);
        assert_eq!(base_reward(u64::MAX), 600_000_000_000);
        // The pre-tail curve at zero supply is far above the floor.
        assert!(base_reward(0) > 600_000_000_000);
        assert_eq!(decompose(600_000_000_000), vec![600_000_000_000]);
        let chunks = decompose(607_482_080_000);
        assert_eq!(chunks.iter().sum::<u64>(), 607_482_080_000);
        assert!(chunks.iter().all(|c| *c > 0));
    }

    #[test]
    fn the_backlog_fits_inside_the_median_weight() {
        let tx = |hash: u8, fee: u64, weight: u64| BacklogTx {
            hash: [hash; 32],
            fee,
            weight,
        };
        let backlog = vec![tx(1, 100, 60_000), tx(2, 200, 300_000), tx(3, 50, 10_000)];
        let (hashes, fees) = fit_backlog(&backlog, 300_000, 200);
        assert_eq!(hashes.len(), 2);
        assert_eq!(fees, 150);
        assert_eq!(hashes[0], [1; 32]);
        assert_eq!(hashes[1], [3; 32]);
    }

    #[test]
    fn a_locally_built_template_is_a_readable_block() {
        let addr = monero_address::MoneroAddress::from_str_with_unchecked_network(
            "41wEN2fCE4HLhknjL2hKi9VbpMUDEt6WuR3J5u4Q5nkfKTnomJ7yFjtBafP4Xkh1xyTN1KBGgGb5xebGgKWyDkRFFduvzGA",
        )
        .expect("test address");
        let spend_key = addr.spend().compress().to_bytes();
        let backlog = vec![BacklogTx {
            hash: [7; 32],
            fee: 1_234_000,
            weight: 2_000,
        }];
        let t = assemble_template(
            16,
            3_824_911,
            [9; 32],
            spend_key,
            [5; 32],
            600_000_000_000,
            &backlog,
            300_000,
            724_970_809_702,
            [3; 32],
            1_796_912_000,
        )
        .expect("template assembles");
        assert_eq!(t.height, 3_824_911);
        assert_eq!(t.seed_height, 3_823_616);
        assert_eq!(t.expected_reward, 600_000_000_000);
        assert_eq!(t.hashing_blob.len(), 76);
        let block = Block::read(&mut t.template_blob.as_slice()).expect("block re-reads");
        let prefix = block.miner_transaction().prefix();
        assert_eq!(prefix.inputs, vec![Input::Gen(3_824_911)]);
        assert_eq!(prefix.additional_timelock, Timelock::Block(3_824_911 + 60));
        let total: u64 = prefix.outputs.iter().map(|o| o.amount.unwrap_or(0)).sum();
        assert_eq!(total, 600_000_000_000 + 1_234_000);
        assert!(prefix.outputs.iter().all(|o| o.key.to_bytes() == spend_key));
        assert_eq!(prefix.extra.len(), 33);
        assert_eq!(prefix.extra[0], 0x01);
        assert_eq!(&prefix.extra[1..], &[5u8; 32]);
        assert_eq!(block.transactions, vec![[7; 32]]);
        let coinbase_at = t.nonce_offset() + NONCE_LEN;
        let at = coinbase_at + t.reserved_offset as usize;
        assert_eq!(t.template_blob[at], 0x01);
        assert_eq!(&t.template_blob[at + 1..at + 33], &[5u8; 32]);
    }

    #[tokio::test]
    #[ignore = "needs a live daemon (cuprated) answering get_miner_data"]
    async fn a_local_template_builds_and_searches_against_a_live_node() {
        let daemon = std::env::var("MINER_TEST_DAEMON")
            .unwrap_or_else(|_| "http://127.0.0.1:18081".to_string());
        let t = build_template_local(
            &daemon,
            "41wEN2fCE4HLhknjL2hKi9VbpMUDEt6WuR3J5u4Q5nkfKTnomJ7yFjtBafP4Xkh1xyTN1KBGgGb5xebGgKWyDkRFFduvzGA",
        )
        .await
        .expect("local template against live node");
        assert!(t.height > 0);
        assert!(t.difficulty > 0);
        let block = Block::read(&mut t.template_blob.as_slice()).expect("block re-reads");
        assert_eq!(block.number(), t.height as usize);
        let control = Arc::new(Control::new());
        let handles = spawn_workers(t, Arc::clone(&control), 2, None);
        std::thread::sleep(Duration::from_secs(3));
        control.stop();
        for h in handles {
            let _ = h.join();
        }
        assert!(control.hashes() > 0, "workers hashed");
        assert!(
            control.error().is_none(),
            "no worker error: {:?}",
            control.error()
        );
    }

    #[test]
    fn a_bad_template_is_refused() {
        let err = parse_template(r#"{"error":{"code":-1,"message":"no"}}"#).unwrap_err();
        assert!(err.contains("get_block_template"), "{err}");
        let err = parse_template(r#"{"result":{"status":"FAIL"}}"#).unwrap_err();
        assert!(err.contains("FAIL"), "{err}");
    }
}
