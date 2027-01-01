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
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering},
        Arc,
    },
    time::Duration,
};

use curve25519_dalek::{EdwardsPoint, Scalar as DalekScalar};
use monero_oxide::{
    block::{Block, BlockHeader},
    ed25519::{CompressedPoint, Scalar as OxideScalar},
    io::VarInt,
    primitives::keccak256,
    transaction::{Input, NotPruned, Output, Timelock, Transaction, TransactionPrefix},
};
use randomx_rs::{RandomXCache, RandomXDataset, RandomXFlag, RandomXVM};
use zeroize::Zeroizing;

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
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": "0",
        "method": "get_block_template",
        "params": {
            "wallet_address": wallet_address,
            "reserve_size": RESERVE_SIZE,
        },
    });
    let ep = crate::node_auth::endpoint(daemon_url).await?;
    let res = ep
        .post_json("json_rpc", &body)
        .await
        .map_err(|e| format!("get_block_template: {e}"))?;
    parse_template(&res.to_string())
}

/// One `/json_rpc` call against the daemon at `daemon_url`.
async fn rpc_call(
    daemon_url: &str,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": "0",
        "method": method,
        "params": params,
    });
    let ep = crate::node_auth::endpoint(daemon_url).await?;
    let res = ep
        .post_json("json_rpc", &body)
        .await
        .map_err(|e| format!("{method}: {e}"))?;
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

/// Generate a uniformly random nonzero ed25519 scalar `r` (reduced mod l)
/// for a coinbase transaction's one-time key derivation.
fn random_nonzero_scalar() -> Zeroizing<DalekScalar> {
    use rand_core::{OsRng, RngCore as _};
    let mut wide = Zeroizing::new([0u8; 64]);
    loop {
        OsRng.fill_bytes(wide.as_mut());
        let r = DalekScalar::from_bytes_mod_order_wide(&wide);
        if r != DalekScalar::ZERO {
            return Zeroizing::new(r);
        }
    }
}

/// The coinbase prefix paying `total` to `(spend_pub, view_pub)` at `height`,
/// using the one-time transaction secret `tx_secret` (`r`):
/// - `tx_extra` carries `0x01 || R` where `R = (r * G).compress()`.
/// - Shared secret `D = (8 * r * A).compress()`.
/// - Each output `i` has stealth key `P_i = H_s(D || varint(i)) * G + B`, and
///   for HF15+ (`major >= 15`) `view_tag_i = Keccak256(b"view_tag" || D || varint(i))[0]`.
/// - For HF12+ (`major >= 12`), emits a single output for `total`; earlier
///   hardforks use decimal [`decompose`].
///
/// Returns the prefix and where `extra` sits in the serialized transaction,
/// which the pane reports as the reserved offset.
fn coinbase_prefix(
    major: u8,
    height: u64,
    total: u64,
    spend_pub: EdwardsPoint,
    view_pub: EdwardsPoint,
    tx_secret: &DalekScalar,
) -> (TransactionPrefix, u64) {
    let tx_pub_bytes = EdwardsPoint::mul_base(tx_secret).compress().to_bytes();
    let shared_secret = (view_pub * tx_secret)
        .mul_by_cofactor()
        .compress()
        .to_bytes();

    let mut extra = Vec::with_capacity(33);
    extra.push(0x01);
    extra.extend_from_slice(&tx_pub_bytes);

    let amounts = if major >= 12 {
        vec![total]
    } else {
        decompose(total)
    };
    let outputs = amounts
        .into_iter()
        .enumerate()
        .map(|(i, amount)| {
            let mut hs_preimage = Vec::with_capacity(40);
            hs_preimage.extend_from_slice(&shared_secret);
            VarInt::write(&i, &mut hs_preimage).expect("Vec write");
            let hs: DalekScalar = OxideScalar::hash(&hs_preimage).into();
            let output_key = (EdwardsPoint::mul_base(&hs) + spend_pub)
                .compress()
                .to_bytes();

            let view_tag = if major >= 15 {
                let mut vt_preimage = Vec::with_capacity(8 + 32 + 8);
                vt_preimage.extend_from_slice(b"view_tag");
                vt_preimage.extend_from_slice(&shared_secret);
                VarInt::write(&i, &mut vt_preimage).expect("Vec write");
                Some(keccak256(&vt_preimage)[0])
            } else {
                None
            };

            Output {
                amount: Some(amount),
                key: CompressedPoint::from(output_key),
                view_tag,
            }
        })
        .collect();

    let prefix = TransactionPrefix {
        additional_timelock: Timelock::Block((height + 60) as usize),
        inputs: vec![Input::Gen(height as usize)],
        outputs,
        extra,
    };
    // Serialized coinbase: version varint, then the prefix, then (for
    // a V2 with no proofs) a trailing RCT-type byte — so the length
    // alone cannot say where `extra` starts. Locate it by content:
    // the tag byte followed by the tx public key, at the tail.
    let probe: Transaction<NotPruned> = Transaction::V2 {
        prefix: prefix.clone(),
        proofs: None,
    };
    let bytes = probe.serialize();
    let needle: Vec<u8> = std::iter::once(0x01).chain(tx_pub_bytes).collect();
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
    spend_pub: EdwardsPoint,
    view_pub: EdwardsPoint,
    tx_secret: &DalekScalar,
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
    let (probe_prefix, _) = coinbase_prefix(major, height, reward, spend_pub, view_pub, tx_secret);
    let probe: Transaction<NotPruned> = Transaction::V2 {
        prefix: probe_prefix,
        proofs: None,
    };
    let coinbase_weight = probe.serialize().len() as u64;
    let (tx_hashes, fees) = fit_backlog(backlog, median_weight, coinbase_weight);
    let total = reward.saturating_add(fees);
    let (prefix, reserved_offset) =
        coinbase_prefix(major, height, total, spend_pub, view_pub, tx_secret);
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
    // already proved its checksum, and both spend and view public keys
    // are needed to derive the one-time stealth output key and view tag.
    let parsed = monero_address::MoneroAddress::from_str_with_unchecked_network(wallet_address)
        .map_err(|e| format!("miner address: {e}"))?;
    let spend_pub: EdwardsPoint = parsed.spend().into();
    let view_pub: EdwardsPoint = parsed.view().into();
    // Fresh nonzero scalar `r` per template so every coinbase derives a
    // unique one-time stealth output key `P = H_s(8rA || i)G + B`.
    let tx_secret = random_nonzero_scalar();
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
        spend_pub,
        view_pub,
        &tx_secret,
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
    let hash_nonce = nonce_offset(&hashing_blob);
    if hash_nonce
        .checked_add(NONCE_LEN)
        .is_none_or(|end| end > hashing_blob.len())
    {
        return Err("get_block_template: hashing blob too short".to_string());
    }
    let tpl_nonce = nonce_offset(&template_blob);
    if tpl_nonce
        .checked_add(NONCE_LEN)
        .is_none_or(|end| end > template_blob.len())
    {
        return Err("get_block_template: template blob too short".to_string());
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
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": "0",
        "method": "submit_block",
        "params": [hex::encode(template_blob)],
    });
    let ep = crate::node_auth::endpoint(daemon_url).await?;
    let res = ep
        .post_json("json_rpc", &body)
        .await
        .map_err(|e| format!("submit_block: {e}"))?;
    if let Some(e) = res.get("error") {
        return Err(format!("submit_block: {e}"));
    }
    Ok(res
        .pointer("/result/block_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string())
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

include!("miner_parts/01.rs");

#[cfg(test)]
#[path = "miner_tests.rs"]
mod tests;
