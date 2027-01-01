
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
