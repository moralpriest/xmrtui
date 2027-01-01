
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
