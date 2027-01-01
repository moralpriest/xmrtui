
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
