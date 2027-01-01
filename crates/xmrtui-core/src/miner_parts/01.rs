
/// The search loop over an already-built VM. Split out so a test can
/// drive it with a cache-mode VM (fast to build, same answers).
pub fn search_with_vm(
    template: &Template,
    control: &Arc<Control>,
    vm: &RandomXVM,
    start: u32,
    stride: u32,
) {
    let stride = stride.max(1);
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
    build_lock: std::sync::Mutex<()>,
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
            build_lock: std::sync::Mutex::new(()),
        }
    }

    /// The dataset for `seed`, building it when this cache holds a
    /// different seed (or none). Concurrent misses serialize on `build_lock`
    /// so two callers never allocate two 2 GiB datasets simultaneously.
    pub fn get(&self, seed: &[u8; 32]) -> Result<RandomXDataset, String> {
        {
            let slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((s, ds)) = &*slot {
                if s == seed {
                    return Ok(ds.clone());
                }
            }
        }
        let _building = self.build_lock.lock().unwrap_or_else(|e| e.into_inner());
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

/// The flags a full-mem VM needs: the recommended set does *not*
/// include `FLAG_FULL_MEM`, and a VM built for the dataset without it
/// is refused outright.
pub fn full_mem_flags() -> RandomXFlag {
    RandomXFlag::get_recommended_flags() | RandomXFlag::FLAG_FULL_MEM
}

/// Build the 2 GiB dataset for `seed` once, share it across workers.
/// This is the slow part of a start (~1 s of cache hashing); the
/// caller runs it off the event loop and caches by seed, so an epoch
/// change is the only time it runs again.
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
            if target.iter().all(|&b| b == 0) {
                return Err("stratum target is zero".to_string());
            }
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
    let at = nonce_offset(&blob);
    if at.checked_add(NONCE_LEN).is_none_or(|end| end > blob.len()) {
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

/// Maximum byte length of a single Stratum JSON-RPC line (64 KiB).
const MAX_STRATUM_LINE: usize = 64 * 1024;

/// Read a single newline-delimited Stratum message bounded to `max_bytes`.
/// Returns `Ok(None)` on EOF and `Err` if a line exceeds `max_bytes`.
async fn read_line_limited<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, String> {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _};
    let mut line = String::new();
    let mut limited = reader.take((max_bytes + 1) as u64);
    let n = limited
        .read_line(&mut line)
        .await
        .map_err(|e| format!("pool read: {e}"))?;
    if n == 0 {
        return Ok(None);
    }
    if line.len() > max_bytes {
        return Err(format!("pool line exceeded {max_bytes} byte safety limit"));
    }
    Ok(Some(line))
}

/// A live TCP JSON-RPC Stratum connection to a Monero mining pool (P2Pool,
/// MoneroOcean, SupportXMR, HashVault, etc.).
pub struct StratumClient {
    reader: tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: tokio::net::tcp::OwnedWriteHalf,
    session_id: String,
    next_id: u64,
    pending_jobs: VecDeque<StratumJob>,
}

impl StratumClient {
    /// Connect to `addr` (`host:port` or `[ipv6]:port`), honoring
    /// [`crate::tor::mode`], log in with `wallet_address`, and return the
    /// client plus the initial [`StratumJob`].
    pub async fn connect(addr: &str, wallet_address: &str) -> Result<(Self, StratumJob), String> {
        Self::connect_with(
            addr,
            wallet_address,
            crate::tor::mode(),
            &crate::tor::socks_addr(),
        )
        .await
    }

    async fn connect_with(
        addr: &str,
        wallet_address: &str,
        mode: crate::tor::Mode,
        proxy: &str,
    ) -> Result<(Self, StratumJob), String> {
        use tokio::io::AsyncWriteExt as _;

        let (host, port) = crate::tor::split_host_port(addr)
            .ok_or_else(|| format!("invalid pool address: {addr}"))?;
        let onion = crate::tor::is_onion_host(&host);
        let loopback = crate::tor::is_loopback_host(&host);

        let stream = match mode {
            crate::tor::Mode::Off => {
                if onion {
                    return Err("a .onion pool needs tor — /set tor on".to_string());
                }
                tokio::time::timeout(
                    Duration::from_secs(10),
                    tokio::net::TcpStream::connect((host.as_str(), port)),
                )
                .await
                .map_err(|_| format!("pool connect timeout: {addr}"))?
                .map_err(|e| format!("pool connect {addr}: {e}"))?
            }
            crate::tor::Mode::On => {
                if onion {
                    crate::tor::socks_connect(proxy, &host, port).await?
                } else {
                    tokio::time::timeout(
                        Duration::from_secs(10),
                        tokio::net::TcpStream::connect((host.as_str(), port)),
                    )
                    .await
                    .map_err(|_| format!("pool connect timeout: {addr}"))?
                    .map_err(|e| format!("pool connect {addr}: {e}"))?
                }
            }
            crate::tor::Mode::Only => {
                if loopback {
                    tokio::time::timeout(
                        Duration::from_secs(10),
                        tokio::net::TcpStream::connect((host.as_str(), port)),
                    )
                    .await
                    .map_err(|_| format!("pool connect timeout: {addr}"))?
                    .map_err(|e| format!("pool connect {addr}: {e}"))?
                } else {
                    // Remote DNS over SOCKS5 (ATYP 3): never invokes OS DNS or direct TCP.
                    crate::tor::socks_connect(proxy, &host, port).await?
                }
            }
        };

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

        let resp_line = tokio::time::timeout(
            Duration::from_secs(10),
            read_line_limited(&mut reader, MAX_STRATUM_LINE),
        )
        .await
        .map_err(|_| "pool login response timeout".to_string())??
        .ok_or_else(|| "pool closed connection on login".to_string())?;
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
                pending_jobs: VecDeque::new(),
            },
            job,
        ))
    }

    /// Wait up to `timeout` for a new `job` push from the pool. Returns
    /// `Ok(None)` on timeout so the caller can poll for found shares.
    pub async fn poll_job(&mut self, timeout: Duration) -> Result<Option<StratumJob>, String> {
        if let Some(job) = self.pending_jobs.pop_front() {
            return Ok(Some(job));
        }
        match tokio::time::timeout(
            timeout,
            read_line_limited(&mut self.reader, MAX_STRATUM_LINE),
        )
        .await
        {
            Err(_) => Ok(None),
            Ok(Err(e)) => Err(e),
            Ok(Ok(None)) => Err("pool closed connection".to_string()),
            Ok(Ok(Some(line))) => {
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

    /// Submit a winning share to the pool and wait for the pool's JSON-RPC
    /// reply matching the request `id`. Interleaved `job` pushes are buffered
    /// for the next [`Self::poll_job`] call.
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

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err("pool submit response timeout".to_string());
            }
            let resp_line = tokio::time::timeout(
                remaining,
                read_line_limited(&mut self.reader, MAX_STRATUM_LINE),
            )
            .await
            .map_err(|_| "pool submit response timeout".to_string())??
            .ok_or_else(|| "pool closed connection on submit".to_string())?;
            let v: serde_json::Value =
                serde_json::from_str(&resp_line).map_err(|e| format!("pool submit json: {e}"))?;
            if v["method"].as_str() == Some("job") {
                if let Ok(job) = parse_stratum_job(&v["params"]) {
                    self.pending_jobs.push_back(job);
                }
                continue;
            }
            if v.get("id").and_then(|x| x.as_u64()) != Some(id) {
                continue;
            }
            if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
                return Err(format!("pool rejected share: {err}"));
            }
            if let Some(status) = v.pointer("/result/status").and_then(|s| s.as_str()) {
                if !status.eq_ignore_ascii_case("OK") {
                    return Err(format!("pool rejected share: {status}"));
                }
            }
            return Ok(());
        }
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
            let at = nonce_offset(&blob);
            if at.checked_add(NONCE_LEN).is_none_or(|end| end > blob.len()) {
                control.report_error("stratum job blob too short for nonce".to_string());
                return;
            }
            let mut nonce = start;
            let mut local_hashes: u64 = 0;
            while !control.stopped() {
                blob[at..at + NONCE_LEN].copy_from_slice(&nonce.to_le_bytes());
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
