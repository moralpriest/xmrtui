//! Key images export/import for accounting on a second machine.
//!
//! A watch-only wallet has no private spend key, so it cannot derive the
//! key image of an output it sees. The spending wallet exports the images
//! it knows; the watch-only wallet imports them, matches each record to
//! the output it belongs to, and the daemon says which are spent. The
//! images stay in the existing per-output field of the wallet file, so
//! there is no new on-disk section: an import just fills the flag in.

use super::*;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

const MAGIC: &[u8; 8] = b"XMRKI002";
const LEGACY_MAGIC: &[u8; 8] = b"XMRKI001";
const FORMAT: &str = "xmrtui-key-images";
const VERSION: u32 = 1;

/// One exported key image, tied to the output it belongs to by
/// `(transaction, index in transaction)` rather than by list position: a
/// two-phase scan can discover the same outputs in a different order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyImageRecord {
    pub txid: [u8; 32],
    pub output: u64,
    pub key_image: [u8; 32],
}

#[derive(Serialize, Deserialize)]
struct FileJson {
    format: String,
    version: u32,
    network: u8,
    view_public: String,
    records: Vec<RecordJson>,
}

#[derive(Serialize, Deserialize)]
struct RecordJson {
    txid: String,
    output: u64,
    key_image: String,
}

/// What importing a file changed in the wallet.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct KeyImageImport {
    pub records: usize,
    pub matched: usize,
    pub unmatched: usize,
    pub spent: usize,
    pub unspent: usize,
    /// Outputs the import marked spent that the wallet still thought
    /// unspent before it.
    pub newly_spent: usize,
    pub spent_amount: u64,
    pub unspent_amount: u64,
}

/// The key-image export as bytes ready for a file.
///
/// The plaintext is JSON (the format can grow without breaking the
/// envelope) and the whole payload is sealed under the view secret key
/// with ChaCha20-Poly1305: a watch-only wallet has that key and can read
/// it, a wallet with a different view key cannot, and a truncated or
/// edited file fails the tag check instead of importing wrong images.
pub fn export_key_images(wallet: &OpenWallet) -> Result<Vec<u8>, String> {
    if wallet.keys.is_view_only() {
        return Err(
            "watch-only wallet has no spend key — export key images from the spending wallet"
                .to_string(),
        );
    }
    let mut records: Vec<KeyImageRecord> = wallet
        .outputs
        .iter()
        .map(|o| KeyImageRecord {
            txid: o.output.transaction(),
            output: o.output.index_in_transaction(),
            key_image: o.key_image,
        })
        .collect();
    // Deterministic file order: scan order depends on when the recent and
    // backfill passes ran, while the outputs themselves do not.
    records.sort_by_key(|r| (r.txid, r.output));

    let view_public = hex::encode(
        EdwardsPoint::mul_base(&wallet.keys.view)
            .compress()
            .to_bytes(),
    );
    let file = FileJson {
        format: FORMAT.to_string(),
        version: VERSION,
        network: network_byte(wallet.network),
        view_public,
        records: records
            .iter()
            .map(|r| RecordJson {
                txid: hex::encode(r.txid),
                output: r.output,
                key_image: hex::encode(r.key_image),
            })
            .collect(),
    };
    let mut plaintext =
        serde_json::to_vec(&file).map_err(|e| format!("key images: could not encode: {e}"))?;

    let mut key = wallet.keys.view.to_bytes();
    let cipher =
        ChaCha20Poly1305::new_from_slice(&key).map_err(|e| format!("key images cipher: {e}"))?;
    key.zeroize();
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    let mut aad = Vec::with_capacity(MAGIC.len() + nonce.len());
    aad.extend_from_slice(MAGIC);
    aad.extend_from_slice(&nonce);
    let ciphertext = cipher
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: plaintext.as_slice(),
                aad: &aad,
            },
        )
        .map_err(|e| format!("key images encrypt: {e}"))?;
    plaintext.zeroize();

    let mut out = Vec::with_capacity(MAGIC.len() + nonce.len() + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Decrypt and validate an export against this wallet without changing
/// anything. Split from [`apply_key_images`] because the caller needs the
/// records before it can ask the daemon which images are spent.
pub fn decode_key_images(wallet: &OpenWallet, data: &[u8]) -> Result<Vec<KeyImageRecord>, String> {
    let header = MAGIC.len() + 12;
    if data.len() < header + 16 {
        return Err("not a key image export file".to_string());
    }
    let magic = &data[..MAGIC.len()];
    let with_aad = magic == MAGIC;
    if !with_aad && magic != LEGACY_MAGIC {
        return Err("not a key image export file".to_string());
    }
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&data[MAGIC.len()..header]);
    let mut key = wallet.keys.view.to_bytes();
    let cipher =
        ChaCha20Poly1305::new_from_slice(&key).map_err(|e| format!("key images cipher: {e}"))?;
    key.zeroize();
    let plaintext = cipher
        .decrypt(
            &Nonce::from(nonce),
            if with_aad {
                Payload {
                    msg: &data[header..],
                    aad: &data[..header],
                }
            } else {
                Payload {
                    msg: &data[header..],
                    aad: &[],
                }
            },
        )
        .map_err(|_| "cannot decrypt the key image file with this wallet's view key".to_string())?;

    let file: FileJson =
        serde_json::from_slice(&plaintext).map_err(|e| format!("bad key image file: {e}"))?;
    if file.format != FORMAT {
        return Err("not an xmrtui key image export".to_string());
    }
    if file.version != VERSION {
        return Err(format!(
            "unsupported key image file version {}",
            file.version
        ));
    }
    if file.network != network_byte(wallet.network) {
        return Err("key images are for a different network".to_string());
    }
    let view_public = hex::encode(
        EdwardsPoint::mul_base(&wallet.keys.view)
            .compress()
            .to_bytes(),
    );
    if file.view_public != view_public {
        return Err("key images are for a different wallet".to_string());
    }

    let parse = |s: &str, what: &str, at: usize| -> Result<[u8; 32], String> {
        let bytes =
            hex::decode(s.trim()).map_err(|_| format!("key images record {at}: bad {what} hex"))?;
        bytes
            .try_into()
            .map_err(|_| format!("key images record {at}: {what} must be 32 bytes"))
    };
    let mut records = Vec::with_capacity(file.records.len());
    for (i, r) in file.records.iter().enumerate() {
        records.push(KeyImageRecord {
            txid: parse(&r.txid, "txid", i + 1)?,
            output: r.output,
            key_image: parse(&r.key_image, "key image", i + 1)?,
        });
    }
    Ok(records)
}

/// Ask the daemon which of the exported key images are spent (1 in a
/// block, 2 in the pool) or unspent (0), in record order.
pub async fn fetch_key_images_status(
    daemon_url: &str,
    records: &[KeyImageRecord],
) -> Result<Vec<u64>, String> {
    let images: Vec<[u8; 32]> = records.iter().map(|r| r.key_image).collect();
    key_image_status(daemon_url, &images).await
}

/// Apply decoded records and their chain status to the wallet.
///
/// Matching is by transaction and output index, so a wallet that found
/// the outputs in a different order (or is watch-only and had a bogus
/// placeholder key image) still gets the right coin. Freezes and coin
/// names move to the imported image when it replaces a placeholder, and
/// outputs the wallet did not see are reported as unmatched rather than
/// guessed at.
pub fn apply_key_images(
    wallet: &mut OpenWallet,
    records: &[KeyImageRecord],
    status: &[u64],
) -> Result<KeyImageImport, String> {
    if status.len() != records.len() {
        return Err("key image status length mismatch".to_string());
    }
    let by_id: HashMap<([u8; 32], u64), usize> = wallet
        .outputs
        .iter()
        .enumerate()
        .map(|(i, o)| ((o.output.transaction(), o.output.index_in_transaction()), i))
        .collect();
    let mut report = KeyImageImport {
        records: records.len(),
        ..Default::default()
    };
    let mut matched: Vec<(usize, KeyImageRecord, bool, u64)> = Vec::new();
    for (i, record) in records.iter().enumerate() {
        if let Some(&idx) = by_id.get(&(record.txid, record.output)) {
            matched.push((idx, *record, status[i] != 0, status[i]));
        } else {
            report.unmatched += 1;
        }
    }
    for (idx, record, now_spent, _status) in matched {
        let old = wallet.outputs[idx].key_image;
        let new = record.key_image;
        if old != new {
            if wallet.key_images.get(&old).copied() == Some(idx) {
                wallet.key_images.remove(&old);
            }
            // Freezes and names are keyed by key image for a rescan; the
            // placeholder of a watch-only wallet is not the real coin id,
            // so carry them to the imported one.
            if wallet.frozen.remove(&old) {
                wallet.frozen.insert(new);
            }
            if let Some(name) = wallet.output_labels.remove(&old) {
                wallet.output_labels.insert(new, name);
            }
            wallet.outputs[idx].key_image = new;
        }
        wallet.key_images.insert(new, idx);

        let was_spent = wallet.outputs[idx].spent;
        wallet.outputs[idx].spent = now_spent;
        let amount = wallet.outputs[idx].amount;
        report.matched += 1;
        if now_spent {
            report.spent += 1;
            report.spent_amount = report.spent_amount.saturating_add(amount);
            if !was_spent {
                report.newly_spent += 1;
            }
        } else {
            report.unspent += 1;
            report.unspent_amount = report.unspent_amount.saturating_add(amount);
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTOR_WORDS: &str = "washing thirsty occur lectures tuesday fainted toxic adapt \
        abnormal memoir nylon mostly building shrugged online ember northern \
        ruby woes dauntless boil family illness inroads northern";

    /// Synthetic output matching the core suite's helper: enough of a
    /// `WalletOutput` to round-trip through serialization and carry an
    /// absolute id.
    fn output(tx: [u8; 32], index: u64, amount: u64, key_image: [u8; 32]) -> StoredOutput {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&tx);
        bytes.extend_from_slice(&index.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&{
            let mut p = [0u8; 32];
            p[0] = 1;
            p
        });
        bytes.extend_from_slice(&[0u8; 32]);
        bytes.extend_from_slice(&{
            let mut s = [0u8; 32];
            s[0] = 1;
            s
        });
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.push(0);
        bytes.push(0); // no subaddress
        bytes.push(0); // no payment id
        bytes.push(0); // no arbitrary data
        let output = WalletOutput::read(&mut &bytes[..]).expect("synthetic output");
        StoredOutput {
            output,
            amount,
            seen_height: 100,
            spent: false,
            key_image,
        }
    }

    fn wallet_with_outputs() -> OpenWallet {
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            1_000,
        );
        let a = output([1; 32], 0, 5_000, [0xA1; 32]);
        let b = output([2; 32], 1, 7_000, [0xB2; 32]);
        for (i, o) in [a, b].into_iter().enumerate() {
            w.key_images.insert(o.key_image, i);
            w.outputs.push(o);
        }
        w
    }

    #[test]
    fn an_export_round_trips_and_updates_a_watch_only_wallet() {
        let spender = wallet_with_outputs();
        let data = export_key_images(&spender).expect("export");
        assert_eq!(&data[..8], b"XMRKI002");
        let mut tampered = data.clone();
        tampered[0] ^= 1;
        assert!(decode_key_images(&spender, &tampered).is_err());

        let nonce = Nonce::from(<[u8; 12]>::try_from(&data[8..20]).expect("nonce"));
        let key = spender.keys.view.to_bytes();
        let plain = ChaCha20Poly1305::new_from_slice(&key)
            .expect("view key length")
            .decrypt(
                &nonce,
                Payload {
                    msg: &data[20..],
                    aad: &data[..20],
                },
            )
            .expect("new export decrypts");
        let legacy_nonce = [0x5a; 12];
        let legacy_cipher = ChaCha20Poly1305::new_from_slice(&key).expect("view key length");
        let legacy_ct = legacy_cipher
            .encrypt(&Nonce::from(legacy_nonce), plain.as_slice())
            .expect("legacy encrypt");
        let mut legacy = b"XMRKI001".to_vec();
        legacy.extend_from_slice(&legacy_nonce);
        legacy.extend_from_slice(&legacy_ct);
        assert_eq!(
            decode_key_images(&spender, &legacy)
                .expect("legacy export decodes")
                .len(),
            2
        );

        // The importer has the same view key but no spend key, and its
        // placeholder images are wrong (as they would be in a watch-only).
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let view = Keys::from_view_only_hex(&keys.view_hex()).unwrap();
        let mut watch = OpenWallet::new(view, Network::Stagenet, 1_000);
        watch.outputs = vec![
            output([1; 32], 0, 5_000, [0x11; 32]),
            output([2; 32], 1, 7_000, [0x22; 32]),
            output([9; 32], 0, 1_000, [0x99; 32]),
        ];
        for (i, o) in watch.outputs.iter().enumerate() {
            watch.key_images.insert(o.key_image, i);
        }
        // A freeze and a name attached to the placeholder follow the coin.
        watch.set_frozen([0x11; 32], true);
        watch.set_output_label([0x11; 32], "savings").expect("name");

        let records = decode_key_images(&watch, &data).expect("decode");
        assert_eq!(records.len(), 2);
        let report = apply_key_images(&mut watch, &records, &[1, 0]).expect("apply");
        assert_eq!(report.records, 2);
        assert_eq!(report.matched, 2);
        assert_eq!(report.unmatched, 0);
        assert_eq!(report.spent, 1);
        assert_eq!(report.unspent, 1);
        assert_eq!(report.newly_spent, 1);
        assert_eq!(report.spent_amount, 5_000);
        assert_eq!(report.unspent_amount, 7_000);

        assert_eq!(watch.outputs[0].key_image, [0xA1; 32]);
        assert!(watch.outputs[0].spent);
        assert_eq!(watch.outputs[1].key_image, [0xB2; 32]);
        assert!(!watch.outputs[1].spent);
        assert_eq!(watch.key_images.get(&[0xA1; 32]), Some(&0));
        assert_eq!(watch.key_images.get(&[0xB2; 32]), Some(&1));
        assert!(!watch.key_images.contains_key(&[0x11; 32]));
        assert!(watch.is_frozen(&[0xA1; 32]));
        assert_eq!(watch.output_label(&[0xA1; 32]), Some("savings"));
        // The matched unspent coin plus the output the file did not know.
        assert_eq!(watch.balance(), 8_000);

        // Exporting from a watch-only wallet would export placeholders.
        assert!(export_key_images(&watch)
            .unwrap_err()
            .contains("watch-only"));
    }

    #[test]
    fn wrong_wallet_and_corrupt_file_are_refused() {
        let spender = wallet_with_outputs();
        let data = export_key_images(&spender).expect("export");

        let other_keys = Keys::generate_mnemonic().0;
        let other = OpenWallet::new(other_keys, Network::Stagenet, 1_000);
        let err = decode_key_images(&other, &data).unwrap_err();
        assert!(err.contains("cannot decrypt"), "{err}");

        let mut bad = data.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        let err = decode_key_images(&spender, &bad).unwrap_err();
        assert!(err.contains("cannot decrypt"), "{err}");

        let err = decode_key_images(&spender, b"not a key image file").unwrap_err();
        assert!(err.contains("not a key image export"), "{err}");
    }

    #[test]
    fn an_import_survives_a_reopen() {
        let dir = std::env::temp_dir().join(format!("xmrtui-key-images-{}", std::process::id()));
        let spender = wallet_with_outputs();
        let data = export_key_images(&spender).expect("export");

        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000);
        w.file = dir.join("w.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        w.outputs = vec![output([1; 32], 0, 5_000, [0x11; 32])];
        w.key_images.insert([0x11; 32], 0);
        let records = decode_key_images(&w, &data).expect("decode");
        let report = apply_key_images(&mut w, &records, &[1, 0]).expect("apply");
        assert_eq!(report.matched, 1);
        assert_eq!(report.unmatched, 1);
        save(&w).expect("save");

        let opened = open(&w.file, "pw", None).expect("open");
        assert!(opened.outputs[0].spent);
        assert_eq!(opened.outputs[0].key_image, [0xA1; 32]);
        assert_eq!(opened.key_images.get(&[0xA1; 32]), Some(&0));
        assert_eq!(opened.balance(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
