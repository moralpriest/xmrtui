//! Spend/view key derivation, mnemonic seed generation, and restore.

use super::*;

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

/// A uniformly random scalar, for wallets created here.
fn random_spend() -> DalekScalar {
    let mut rng = OsRng;
    let mut wide = Zeroizing::new([0u8; 64]);
    rng.fill_bytes(wide.as_mut());
    DalekScalar::from_bytes_mod_order_wide(&wide)
}

/// wallet2's seed offset: `cn_slow_hash(passphrase)` variant 0, reduced
/// mod l. Creation adds it to the spend key before encoding the words;
/// restore subtracts it again.
#[cfg(feature = "seed-passphrase")]
fn passphrase_offset(passphrase: &str) -> Result<Zeroizing<DalekScalar>, String> {
    let hash = cryptonight::cryptonight(passphrase.as_bytes(), passphrase.len(), 0);
    let bytes: [u8; 32] = hash
        .try_into()
        .map_err(|_| "passphrase hash was not 32 bytes".to_string())?;
    Ok(Zeroizing::new(DalekScalar::from_bytes_mod_order(bytes)))
}

/// Without the feature the hash cannot be computed. Deriving a different
/// wallet from the same words would look exactly like a lost balance, so
/// this is a refusal rather than a best effort.
#[cfg(not(feature = "seed-passphrase"))]
fn passphrase_offset(_passphrase: &str) -> Result<Zeroizing<DalekScalar>, String> {
    Err(
        "this build cannot use a seed passphrase — rebuild with --features seed-passphrase"
            .to_string(),
    )
}

/// Mnemonic languages, English first: the first list that parses wins.
const SEED_LANGUAGES: [Language; 13] = [
    Language::English,
    Language::Chinese,
    Language::Dutch,
    Language::French,
    Language::Spanish,
    Language::German,
    Language::Italian,
    Language::Portuguese,
    Language::Japanese,
    Language::Russian,
    Language::Esperanto,
    Language::Lojban,
    Language::DeprecatedEnglish,
];

/// Collapse runs of whitespace (a seed pasted out of a chat window wraps
/// over several lines) and drop zero-width characters, which are invisible
/// in a paste but not part of any word.
fn normalize_seed(words: &str) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::with_capacity(words.len()));
    for word in words.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(
            word.chars()
                .filter(|c| !matches!(c, '\u{feff}' | '\u{200b}')),
        );
    }
    out
}

/// Map a 2-letter UI language code to the matching Monero mnemonic language.
pub fn seed_language_from_code(code: &str) -> Language {
    match code.trim().to_ascii_lowercase().as_str() {
        "es" => Language::Spanish,
        "fr" => Language::French,
        "de" => Language::German,
        "pt" => Language::Portuguese,
        "ru" => Language::Russian,
        "zh" => Language::Chinese,
        "ja" => Language::Japanese,
        "nl" => Language::Dutch,
        "it" => Language::Italian,
        _ => Language::English,
    }
}

impl Keys {
    /// Whether this wallet has no private spend key (watch-only / view-only).
    pub fn is_view_only(&self) -> bool {
        *self.spend == DalekScalar::ZERO
    }

    /// Private spend key as 64 lowercase hex chars (`Zeroizing`).
    pub fn spend_hex(&self) -> Zeroizing<String> {
        Zeroizing::new(hex::encode(self.spend.to_bytes()))
    }

    /// Private view key as 64 lowercase hex chars (`Zeroizing`).
    pub fn view_hex(&self) -> Zeroizing<String> {
        Zeroizing::new(hex::encode(self.view.to_bytes()))
    }

    /// Construct a watch-only key pair from a 64-char hex private view key.
    pub fn from_view_only_hex(view_hex: &str) -> Result<Self, String> {
        let bytes =
            hex::decode(view_hex.trim()).map_err(|e| format!("invalid view key hex: {e}"))?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| "view key must be 32 bytes (64 hex chars)".to_string())?;
        let view = DalekScalar::from_canonical_bytes(arr)
            .into_option()
            .ok_or("view key is not a canonical ed25519 scalar")?;
        Ok(Self {
            spend: Zeroizing::new(DalekScalar::ZERO),
            view: Zeroizing::new(view),
        })
    }

    /// Fresh wallet: random 25-word English mnemonic. Returns the keys plus
    /// the words, shown once for backup.
    pub fn generate_mnemonic() -> (Self, Zeroizing<String>) {
        Self::generate_mnemonic_with_passphrase("").expect("an empty passphrase cannot fail")
    }

    /// Fresh wallet in a chosen mnemonic `language` with optional `passphrase`.
    pub fn generate_mnemonic_in(
        language: Language,
        passphrase: &str,
    ) -> Result<(Self, Zeroizing<String>), String> {
        if passphrase.is_empty() {
            let mut rng = OsRng;
            let seed = Seed::new(&mut rng, language);
            let words = seed.to_string();
            let keys = Self::from_seed_words(&words).expect("fresh seed parses");
            return Ok((keys, words));
        }
        let spend = random_spend();
        let encoded = Zeroizing::new(spend + *passphrase_offset(passphrase)?);
        let seed = Seed::from_entropy(language, Zeroizing::new(encoded.to_bytes()))
            .expect("a sum of two scalars is canonical");
        let words = seed.to_string();
        Ok((
            Self {
                spend: Zeroizing::new(spend),
                view: Zeroizing::new(derive_view(&spend)),
            },
            words,
        ))
    }

    /// Fresh wallet whose words only restore together with `passphrase`.
    pub fn generate_mnemonic_with_passphrase(
        passphrase: &str,
    ) -> Result<(Self, Zeroizing<String>), String> {
        Self::generate_mnemonic_in(Language::English, passphrase)
    }

    /// Restore from 25 (or 24) mnemonic words.
    ///
    /// The language is detected from the words: Monero's word lists are
    /// disjoint enough that a checksum-bearing seed only parses under its
    /// own, and a 24-word seed only matches a list containing all of them.
    /// English is tried first because it is by far the common case.
    pub fn from_seed_words(words: &str) -> Result<Self, String> {
        Self::from_seed_words_with_passphrase(words, "")
    }

    /// Restore a seed that was set up with a passphrase.
    ///
    /// The words encode the offset spend key, so the offset has to come
    /// back off before anything is derived from it. An empty passphrase
    /// is the plain seed, exactly as wallet2 treats it.
    pub fn from_seed_words_with_passphrase(words: &str, passphrase: &str) -> Result<Self, String> {
        let keys = Self::parse_seed_words(words)?;
        if passphrase.is_empty() {
            return Ok(keys);
        }
        let offset = passphrase_offset(passphrase)?;
        let spend = *keys.spend - *offset;
        Ok(Self {
            spend: Zeroizing::new(spend),
            view: Zeroizing::new(derive_view(&spend)),
        })
    }

    fn parse_seed_words(words: &str) -> Result<Self, String> {
        let words = normalize_seed(words);
        // Count first: the parser panics (not Err) on any other length,
        // and a truncated paste must be a message, not a crash.
        let n = words.split_whitespace().count();
        if n != 24 && n != 25 {
            return Err(format!("expected 24 or 25 words, got {n}"));
        }
        // Try the words as pasted, then lowercased: most lists are
        // lowercase (so an up-cased copy still restores) while German's
        // nouns are capitalised (so lowering it must not be the only try).
        if let Some(keys) = Self::from_normalized_seed(&words) {
            return Ok(keys);
        }
        let lowered = Zeroizing::new(words.to_lowercase());
        if *lowered != *words {
            if let Some(keys) = Self::from_normalized_seed(&lowered) {
                return Ok(keys);
            }
        }
        Err("invalid seed — check the word count, spelling, order and checksum word".to_string())
    }

    fn from_normalized_seed(words: &str) -> Option<Self> {
        SEED_LANGUAGES.iter().find_map(|&language| {
            let seed = Seed::from_string(language, Zeroizing::new(words.to_string())).ok()?;
            let entropy = seed.entropy();
            let spend = Option::from(DalekScalar::from_canonical_bytes(*entropy))?;
            Some(Self {
                spend: Zeroizing::new(spend),
                view: Zeroizing::new(derive_view(&spend)),
            })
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

    /// The 25 English words these keys restore from.
    ///
    /// A wallet file holds scalars, not words, so this encodes the spend
    /// key again. What comes back always restores *this* wallet without a
    /// passphrase, which is not necessarily the phrase written down at
    /// creation: a wallet made with an offset has words that encode
    /// `spend + offset` and only work alongside that passphrase.
    pub fn mnemonic(&self) -> Result<Zeroizing<String>, String> {
        let seed = Seed::from_entropy(Language::English, Zeroizing::new(self.spend.to_bytes()))
            .ok_or("these keys have no seed form — back up the key pair instead")?;
        Ok(seed.to_string())
    }
}

/// Register the subaddresses in `0..accounts` × `0..=minors` that are
/// not registered yet, and report whether the range grew.
///
/// Registration derives one spend key per subaddress and then costs
/// nothing per block: the scan is a map lookup of each output's key, not
/// a loop over the lookahead. Index (0, 0) is the main address, which
/// the scanner always knows; registering it would add the wrong key
/// offset to main-address outputs.
pub(super) fn register_subaddresses(
    scanner: &mut Scanner,
    registered: (u32, u32),
    accounts: u32,
    minors: u32,
) -> bool {
    if accounts <= registered.0 && minors <= registered.1 {
        return false;
    }
    let accounts = accounts.max(registered.0);
    let minors = minors.max(registered.1);
    for account in 0..accounts {
        // A new account starts at its own main address (index 0); the
        // ones already covered only gain the minors above what they had.
        let from = if account < registered.0 {
            registered.1 + 1
        } else {
            0
        };
        for address in from..=minors {
            let Some(index) = SubaddressIndex::new(account, address) else {
                continue; // (0, 0) is the main address
            };
            scanner.register_subaddress(index);
        }
    }
    true
}

/// How far the scanned range has to grow to keep [`SUBADDRESS_LOOKAHEAD`]
/// clear of the highest index the chain has used, or `None` while it
/// already does.
///
/// wallet2 expands its lookahead the same way, from the last index seen.
/// Growing means blocks already scanned were read without those keys, so
/// a caller must rewind and read them again; the reward is that a wallet
/// handed out hundreds of deposit addresses does not go blind at 200.
pub(super) fn widened_range(
    used_account: u32,
    used_minor: u32,
    accounts: u32,
    minors: u32,
) -> Option<(u32, u32)> {
    let at_minor_edge = used_minor.saturating_add(1) >= minors;
    let at_account_edge = used_account.saturating_add(1) >= accounts;
    if !at_minor_edge && !at_account_edge {
        return None;
    }
    Some((
        if at_account_edge {
            used_account
                .saturating_add(1)
                .saturating_add(SUBADDRESS_ACCOUNTS)
        } else {
            accounts
        },
        if at_minor_edge {
            used_minor
                .saturating_add(1)
                .saturating_add(SUBADDRESS_LOOKAHEAD)
        } else {
            minors
        },
    ))
}

/// Group `(subaddress, amount, seen_height, spent)` rows by address and
/// sort them. Pure, so the ordering and the spend-lock split can be
/// tested without a chain to scan.
pub(super) fn fold_balances(
    rows: impl Iterator<Item = (Option<(u32, u32)>, u64, bool)>,
) -> Vec<AddressBalance> {
    let mut by_addr: BTreeMap<Option<(u32, u32)>, AddressBalance> = BTreeMap::new();
    by_addr.insert(
        None,
        AddressBalance {
            subaddress: None,
            amount: 0,
        },
    );
    for (subaddress, amount, spent) in rows {
        if spent {
            continue;
        }
        let entry = by_addr.entry(subaddress).or_insert(AddressBalance {
            subaddress,
            amount: 0,
        });
        entry.amount += amount;
    }
    let mut out: Vec<AddressBalance> = by_addr.into_values().collect();
    // Ties keep the index order the map already has, so the list does not
    // reshuffle between frames.
    out.sort_by_key(|a| std::cmp::Reverse(a.amount));
    out
}

/// Key image for one of our outputs (marks spends when seen on-chain).
pub fn key_image(keys: &Keys, output: &WalletOutput) -> [u8; 32] {
    let offset: DalekScalar = output.key_offset().into();
    let priv_key = *keys.spend + offset;
    let hp: EdwardsPoint = Point::biased_hash(output.key().compress().to_bytes()).into();
    (priv_key * hp).compress().to_bytes()
}
