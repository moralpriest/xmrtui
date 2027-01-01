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
