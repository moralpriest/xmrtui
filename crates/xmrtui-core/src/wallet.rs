//! Real wallet logic on top of `monero-wallet`.
//!
//! Keys, encrypted store, background scanning, sends. CLSAG only, so
//! pre-RingCT outputs can't be spent. Main address only in v1 (no
//! subaddress registration yet).

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use argon2::Argon2;
use chacha20poly1305::{aead::Aead, ChaCha20Poly1305, KeyInit, Nonce};
use curve25519_dalek::{EdwardsPoint, Scalar as DalekScalar};
use monero_seed::{Language, Seed};
use rand::rngs::OsRng;
use zeroize::{Zeroize, Zeroizing};

use monero_address::Network;
use monero_daemon_rpc::MoneroDaemon;
use monero_simple_request_rpc::SimpleRequestTransport;
use monero_wallet::{
    address::MoneroAddress,
    ed25519::{Point, Scalar},
    interface::{
        FeePriority, ProvidesBlockchainMeta, ProvidesScannableBlocks, ProvidesUnvalidatedFeeRates,
        PublishTransaction,
    },
    send::{Change, SignableTransaction},
    OutputWithDecoys, Scanner, ViewPair, WalletOutput,
};
use monero_oxide::{ringct::RctType, transaction::Input};

pub type Daemon = MoneroDaemon<SimpleRequestTransport>;

/// Monero's 10-block spend lock for new outputs.
pub const UNLOCK_WINDOW: u64 = 10;
pub const RING_LEN: u8 = 16;
const MAGIC: &[u8; 8] = b"XMRWAL01";

// --- keys ---------------------------------------------------------------

#[derive(Clone)]
pub struct Keys {
    pub spend: Zeroizing<DalekScalar>,
    pub view: Zeroizing<DalekScalar>,
}

/// Deterministic view derivation, wallet2-compatible:
/// `view = Keccak256(spend) mod l`.
fn derive_view(spend: &DalekScalar) -> DalekScalar {
    Scalar::hash(spend.to_bytes()).into()
}

impl Keys {
    /// Fresh wallet: random 25-word English mnemonic. Returns the keys plus
    /// the words, shown once for backup.
    pub fn generate_mnemonic() -> (Self, Zeroizing<String>) {
        let mut rng = OsRng;
        let seed = Seed::new(&mut rng, Language::English);
        let words = seed.to_string();
        let keys = Self::from_seed_words(&words).expect("fresh seed parses");
        (keys, words)
    }

    /// Restore from 25 (or 24) English mnemonic words.
    pub fn from_seed_words(words: &str) -> Result<Self, String> {
        // Count first: the parser panics (not Err) on any other length,
        // and a truncated paste must be a message, not a crash.
        let n = words.split_whitespace().count();
        if n != 24 && n != 25 {
            return Err(format!("expected 24 or 25 words, got {n}"));
        }
        let seed = Seed::from_string(
            Language::English,
            Zeroizing::new(words.trim().to_string()),
        )
        .map_err(|e| format!("invalid seed: {e}"))?;
        let entropy = seed.entropy();
        let spend = Option::from(DalekScalar::from_canonical_bytes(*entropy))
            .ok_or_else(|| "seed out of range".to_string())?;
        Ok(Self {
            spend: Zeroizing::new(spend),
            view: Zeroizing::new(derive_view(&spend)),
        })
    }

    /// Restore from `spendhex:viewhex`.
    pub fn from_pair_hex(s: &str) -> Result<Self, String> {
        let (spend_h, view_h) = s
            .trim()
            .split_once(':')
            .ok_or_else(|| "expected SPENDHEX:VIEWHEX".to_string())?;
        let parse = |h: &str, what: &str| {
            let b = hex::decode(h.trim()).map_err(|_| format!("invalid {what} hex"))?;
            if b.len() != 32 {
                return Err(format!("{what} must be 32 bytes"));
            }
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&b);
            Option::from(DalekScalar::from_canonical_bytes(arr))
                .ok_or_else(|| format!("{what} out of range"))
        };
        Ok(Self {
            spend: Zeroizing::new(parse(spend_h, "spend key")?),
            view: Zeroizing::new(parse(view_h, "view key")?),
        })
    }

    pub fn view_pair(&self) -> ViewPair {
        let spend_pub = EdwardsPoint::mul_base(&self.spend);
        ViewPair::new(
            Point::from(spend_pub),
            Zeroizing::new(Scalar::from(*self.view)),
        )
        .expect("keypair built from valid scalars")
    }

    pub fn main_address(&self, network: Network) -> String {
        self.view_pair().legacy_address(network).to_string()
    }
}

/// Key image for one of our outputs (marks spends when seen on-chain).
pub fn key_image(keys: &Keys, output: &WalletOutput) -> [u8; 32] {
    let offset: DalekScalar = output.key_offset().into();
    let priv_key = *keys.spend + offset;
    let hp: EdwardsPoint = Point::biased_hash(output.key().compress().to_bytes()).into();
    (priv_key * hp).compress().to_bytes()
}

// --- history / outputs --------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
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
}

#[derive(Clone)]
pub struct StoredOutput {
    pub output: WalletOutput,
    pub amount: u64,
    pub seen_height: u64,
    pub spent: bool,
    pub key_image: [u8; 32],
}

pub struct OpenWallet {
    pub keys: Keys,
    pub network: Network,
    pub restore_height: u64,
    pub scanned: u64,
    pub scanner: Scanner,
    pub outputs: Vec<StoredOutput>,
    pub seen_keys: HashSet<[u8; 32]>,
    pub key_images: HashMap<[u8; 32], usize>,
    pub history: Vec<HistoryEntry>,
    pub file: PathBuf,
    pub password: Zeroizing<String>,
}

impl OpenWallet {
    pub fn new(keys: Keys, network: Network, restore_height: u64) -> Self {
        let pair = keys.view_pair();
        Self {
            keys,
            network,
            restore_height,
            scanned: restore_height,
            scanner: Scanner::new(pair),
            outputs: vec![],
            seen_keys: HashSet::new(),
            key_images: HashMap::new(),
            history: vec![],
            file: PathBuf::new(),
            password: Zeroizing::new(String::new()),
        }
    }

    pub fn address(&self) -> String {
        self.keys.main_address(self.network)
    }

    pub fn balance(&self) -> u64 {
        self.outputs
            .iter()
            .filter(|o| !o.spent)
            .map(|o| o.amount)
            .sum()
    }

    pub fn unlocked_balance(&self, tip: u64) -> u64 {
        self.outputs
            .iter()
            .filter(|o| !o.spent && o.seen_height + UNLOCK_WINDOW <= tip)
            .map(|o| o.amount)
            .sum()
    }

    /// Ingest freshly scanned outputs (burning-bug duplicates skipped).
    pub fn ingest(&mut self, found: Vec<(WalletOutput, u64)>) {
        for (output, height) in found {
            let key = output.key().compress().to_bytes();
            if !self.seen_keys.insert(key) {
                continue; // burning-bug duplicate: unspendable, skip
            }
            let amount = output.commitment().amount;
            let tx_hash = output.transaction();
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
            self.history.push(HistoryEntry {
                kind: EntryKind::In,
                height,
                amount,
                tx_hash,
                label: "received".to_string(),
            });
        }
    }

    /// Mark our outputs spent by key image (detects spends incl. restores).
    pub fn mark_spent_images(&mut self, images: &[[u8; 32]], height: u64) -> Vec<u64> {
        let mut newly = vec![];
        for img in images {
            if let Some(&idx) = self.key_images.get(img) {
                if !self.outputs[idx].spent {
                    self.outputs[idx].spent = true;
                    newly.push(self.outputs[idx].amount);
                    let tx_hash = self.outputs[idx].output.transaction();
                    self.history.push(HistoryEntry {
                        kind: EntryKind::Out,
                        height,
                        amount: self.outputs[idx].amount,
                        tx_hash,
                        label: "spent".to_string(),
                    });
                }
            }
        }
        newly
    }
}

// --- scanning -----------------------------------------------------------

pub struct ScanBatch {
    pub to_height: u64,
    pub new_outputs: usize,
}

/// Scan blocks `[from, from + count)`, capped at the tip.
pub async fn scan_batch(
    daemon: &Daemon,
    wallet: &mut OpenWallet,
    from: u64,
    count: u64,
) -> Result<ScanBatch, String> {
    let tip = daemon
        .latest_block_number()
        .await
        .map_err(|e| format!("tip: {e}"))? as u64;
    let end = (from + count).min(tip + 1);
    let mut new_outputs = 0;
    for h in from..end {
        let block = daemon
            .scannable_block_by_number(h as usize)
            .await
            .map_err(|e| format!("block {h}: {e}"))?;
        // Collect key images to detect our spends (miner tx only
        // creates coins, so only non-miner transactions can spend).
        let mut images = vec![];
        for tx in block.transactions.iter() {
            for input in tx.prefix().inputs.iter() {
                if let Input::ToKey { key_image, .. } = input {
                    images.push(key_image.to_bytes());
                }
            }
        }
        if !images.is_empty() {
            wallet.mark_spent_images(&images, h);
        }
        let found: Vec<(WalletOutput, u64)> = wallet
            .scanner
            .scan(block)
            .map_err(|e| format!("scan {h}: {e}"))?
            .ignore_additional_timelock()
            .into_iter()
            .map(|o| (o, h))
            .collect();
        new_outputs += found.len();
        wallet.ingest(found);
    }
    wallet.scanned = wallet.scanned.max(end);
    Ok(ScanBatch {
        to_height: end,
        new_outputs,
    })
}

// --- sending ------------------------------------------------------------

pub struct SendResult {
    pub tx_hash: [u8; 32],
    pub inputs_sum: u64,
    pub n_inputs: usize,
}

/// Build, sign and publish. Selects the 2 oldest unlocked outputs
/// (wallet2-like), adding more only if the build won't cover amount+fee.
pub async fn build_and_send(
    daemon: &Daemon,
    wallet: &mut OpenWallet,
    dest: &MoneroAddress,
    amount: u64,
    tip: u64,
) -> Result<SendResult, String> {
    let mut candidates: Vec<usize> = wallet
        .outputs
        .iter()
        .enumerate()
        .filter(|(_, o)| !o.spent && o.seen_height + UNLOCK_WINDOW <= tip)
        .map(|(i, _)| i)
        .collect();
    candidates.sort_by_key(|&i| wallet.outputs[i].seen_height);
    if candidates.is_empty() {
        return Err("no unlocked outputs (wait 10 blocks after receiving)".to_string());
    }

    let fee_rate = daemon
        .fee_rate(FeePriority::Normal)
        .await
        .map_err(|e| format!("fee rate: {e}"))?;

    let pair = wallet.keys.view_pair();
    let view_bytes: [u8; 32] = wallet.keys.view.to_bytes();
    let spend_scalar = Zeroizing::new(Scalar::from(*wallet.keys.spend));
    let mut rng = OsRng;

    let mut n = 2.min(candidates.len());
    loop {
        let idxs = &candidates[..n];
        let mut inputs = Vec::with_capacity(idxs.len());
        for &i in idxs {
            let out = wallet.outputs[i].output.clone();
            let with_decoys =
                OutputWithDecoys::new(&mut rng, daemon, RING_LEN, tip as usize, out)
                    .await
                    .map_err(|e| format!("decoys: {e}"))?;
            inputs.push(with_decoys);
        }
        let change = Change::new(pair.clone(), None);
        match SignableTransaction::new(
            RctType::ClsagBulletproofPlus,
            Zeroizing::new(view_bytes),
            inputs,
            vec![(*dest, amount)],
            change,
            vec![],
            fee_rate,
        ) {
            Ok(signable) => {
                let tx = signable
                    .sign(&mut rng, &spend_scalar)
                    .map_err(|e| format!("sign: {e}"))?;
                let hash = tx.hash();
                daemon
                    .publish_transaction(&tx)
                    .await
                    .map_err(|e| format!("publish: {e}"))?;
                let inputs_sum: u64 = idxs.iter().map(|&i| wallet.outputs[i].amount).sum();
                for &i in idxs {
                    wallet.outputs[i].spent = true;
                }
                wallet.history.push(HistoryEntry {
                    kind: EntryKind::Out,
                    height: tip,
                    amount,
                    tx_hash: hash,
                    label: format!("sent to {dest}"),
                });
                return Ok(SendResult {
                    tx_hash: hash,
                    inputs_sum,
                    n_inputs: idxs.len(),
                });
            }
            Err(e) => {
                let msg = e.to_string();
                if n < candidates.len() {
                    n += 1; // maybe just needs more inputs (fee coverage)
                    continue;
                }
                return Err(format!("build: {msg}"));
            }
        }
    }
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

fn argon_key(password: &str, salt: &[u8; 16]) -> Result<[u8; 32], String> {
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| format!("argon2: {e}"))?;
    Ok(key)
}

fn default_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".xmrtui").join("wallets")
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
    let mut p = Vec::new();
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

    let mut rng = OsRng;
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    use rand::RngCore as _;
    rng.fill_bytes(&mut salt);
    rng.fill_bytes(&mut nonce);
    let mut key = argon_key(&wallet.password, &salt)?;
    let ct = ChaCha20Poly1305::new_from_slice(&key)
        .map_err(|e| format!("cipher: {e}"))?
        .encrypt(Nonce::from_slice(&nonce), p.as_slice())
        .map_err(|e| format!("encrypt: {e}"))?;
    key.zeroize();

    let mut file = MAGIC.to_vec();
    file.extend_from_slice(&salt);
    file.extend_from_slice(&nonce);
    file.extend_from_slice(&ct);
    if let Some(parent) = wallet.file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir: {e}"))?;
    }
    std::fs::write(&wallet.file, file).map_err(|e| format!("write: {e}"))?;
    Ok(())
}

pub fn open(
    path: &Path,
    password: &str,
    address_check: Option<Network>,
) -> Result<OpenWallet, String> {
    let raw = std::fs::read(path).map_err(|e| format!("read: {e}"))?;
    if raw.len() < 8 + 16 + 12 || &raw[..8] != MAGIC {
        return Err("not an xmrtui wallet file".to_string());
    }
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    salt.copy_from_slice(&raw[8..24]);
    nonce.copy_from_slice(&raw[24..36]);
    let mut key = argon_key(password, &salt)?;
    let pt = ChaCha20Poly1305::new_from_slice(&key)
        .map_err(|e| format!("cipher: {e}"))?
        .decrypt(Nonce::from_slice(&nonce), &raw[36..])
        .map_err(|_| "wrong password or corrupt file".to_string())?;
    key.zeroize();

    let mut pos = 0;
    let network = network_from_byte(pt[pos])?;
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
        let len = get_u64(&pt, &mut pos)? as usize;
        if pos + len > pt.len() {
            return Err("wallet file truncated".to_string());
        }
        let output =
            WalletOutput::read(&mut &pt[pos..pos + len]).map_err(|_| "bad output".to_string())?;
        pos += len;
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
        let llen = get_u64(&pt, &mut pos)? as usize;
        if pos + llen > pt.len() {
            return Err("wallet file truncated".to_string());
        }
        let label = String::from_utf8_lossy(&pt[pos..pos + llen]).into_owned();
        pos += llen;
        history.push(HistoryEntry {
            kind,
            height,
            amount,
            tx_hash,
            label,
        });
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
    wallet.file = path.to_path_buf();
    wallet.password = Zeroizing::new(password.to_string());
    Ok(wallet)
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
    let s = format_xmr(pico);
    s.trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

// ponytail: runnable checks for the money paths (amounts, seeds).
#[cfg(test)]
mod tests {
    use super::*;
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

    /// wallet2-compatible vector from monero-seed's own test suite
    /// (English, 24 words, no checksum word).
    const VECTOR_WORDS: &str = "washing thirsty occur lectures tuesday fainted toxic adapt \
        abnormal memoir nylon mostly building shrugged online ember northern \
        ruby woes dauntless boil family illness inroads northern";
    const VECTOR_SPEND: &str =
        "c0af65c0dd837e666b9d0dfed62745f4df35aed7ea619b2798a709f0fe545403";
    const VECTOR_VIEW: &str =
        "513ba91c538a5a9069e0094de90e927c0cd147fa10428ce3ac1afd49f63e3b01";

    #[test]
    fn mnemonic_vector_matches_wallet2() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        assert_eq!(hex::encode(keys.spend.to_bytes()), VECTOR_SPEND);
        assert_eq!(hex::encode(keys.view.to_bytes()), VECTOR_VIEW);
    }

    #[test]
    fn mnemonic_round_trip_25_words() {
        let (keys, words) = Keys::generate_mnemonic();
        assert_eq!(words.split_whitespace().count(), 25);
        let again = Keys::from_seed_words(&words).unwrap();
        assert_eq!(keys.spend.to_bytes(), again.spend.to_bytes());
        assert_eq!(keys.view.to_bytes(), again.view.to_bytes());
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
        assert!(Keys::from_seed_words(
            &format!("{} extra", VECTOR_WORDS)
        )
        .is_err());
        assert!(Keys::from_seed_words("").is_err());
        assert!(Keys::from_seed_words("not a seed at all").is_err());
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

    /// Live health map of every curated remote: transport, tip, and the
    /// exact block-fetch step `scan_batch` starts with. Run explicitly:
    /// `cargo test -p xmrtui-core -- --ignored live_ --nocapture`.
    /// Skipped otherwise: needs network and public RPCs.
    #[tokio::test]
    #[ignore]
    async fn live_scannable_block_probe() {
        use monero_wallet::interface::ProvidesBlockchainMeta;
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
                let block = daemon
                    .scannable_block_by_number(tip.saturating_sub(2) as usize)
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
    /// `scan_batch` (the exact call `scan_loop` makes), assert the scan
    /// position advances. Run explicitly with `-- --ignored live_`.
    #[tokio::test]
    #[ignore]
    async fn live_scan_batch_advances() {
        use monero_wallet::interface::ProvidesBlockchainMeta;
        use std::time::Duration;
        let url = "http://xmr-node.cakewallet.com:18081".to_string();
        let daemon =
            SimpleRequestTransport::with_custom_timeout(url, Duration::from_secs(10))
                .await
                .expect("transport");
        let tip = daemon.latest_block_number().await.expect("tip") as u64;
        let (keys, _) = Keys::generate_mnemonic();
        let mut w = OpenWallet::new(keys, Network::Mainnet, tip.saturating_sub(12));
        let from = w.scanned;
        let batch = tokio::time::timeout(
            Duration::from_secs(120),
            scan_batch(&daemon, &mut w, from, 10),
        )
        .await
        .expect("batch timeout")
        .expect("scan_batch");
        assert!(w.scanned >= tip.saturating_sub(2), "scanned {}", w.scanned);
        println!("scanned to {} (+{} outputs)", batch.to_height, batch.new_outputs);
    }

    #[test]
    fn list_wallets_sorted_xmrw_only() {
        let dir = std::env::temp_dir().join(format!(
            "xmrtui-list-test-{}",
            std::process::id()
        ));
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
    fn mnemonic_bad_checksum_rejected() {
        let (_, words) = Keys::generate_mnemonic();
        // Swap two words: checksum (bound to order) must fail.
        let mut w: Vec<&str> = words.split_whitespace().collect();
        w.swap(0, 1);
        assert!(Keys::from_seed_words(&w.join(" ")).is_err());
    }
}
