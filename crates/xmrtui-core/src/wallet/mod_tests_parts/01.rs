
    /// Addresses handed out must be distinct, derivable, and still the
    /// same after a restart: a payer told `0/2` pays an address that has
    /// to exist forever, and the next payer must not get it again.
    #[test]
    fn subaddresses_are_handed_out_in_order_and_remembered() {
        let dir = tmp_dir("issue");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("s.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        assert_eq!(w.issued_subaddresses(), 0);
        assert_eq!(w.last_subaddress(), None, "nothing to offer yet");

        let first = w.new_subaddress();
        assert_eq!(first, (0, 1), "(0, 0) is the main address");
        assert_eq!(w.new_subaddress(), (0, 2));
        let third = w.new_subaddress();
        assert_eq!(third, (0, 3));
        let addr = w.address_for(Some(third)).expect("derivable");
        assert_ne!(addr, w.address(), "a subaddress is not the main one");
        assert_eq!(w.issued_subaddresses(), 3);
        assert_eq!(w.last_subaddress(), Some(third));

        save(&w).expect("save");
        let mut opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.issued_subaddresses(), 3, "the count survives");
        assert_eq!(opened.address_for(Some(third)).unwrap(), addr);
        assert_eq!(opened.new_subaddress(), (0, 4), "and does not repeat");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An index the chain already shows must not be handed out, even when
    /// this app never issued it: a CLI wallet's deposit address that was
    /// used once would otherwise be handed to a second payer.
    #[test]
    fn an_address_the_chain_has_used_is_never_handed_out() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.history.push(HistoryEntry {
            kind: EntryKind::In,
            height: 1_000_010,
            amount: 5,
            tx_hash: [7; 32],
            label: "received".to_string(),
            subaddress: Some((0, 12)),
            time: 0,
            fee: None,
            hex: None,
            note: None,
        });
        // Another account's index says nothing about account 0's.
        w.history.push(HistoryEntry {
            kind: EntryKind::In,
            height: 1_000_011,
            amount: 5,
            tx_hash: [8; 32],
            label: "received".to_string(),
            subaddress: Some((3, 15)),
            time: 0,
            fee: None,
            hex: None,
            note: None,
        });
        // Nothing was handed out, but three of account 0's addresses
        // exist, so the receive pane can walk to them.
        assert_eq!(w.issued_subaddresses(), 0);
        assert_eq!(w.known_subaddresses(), 12);
        assert_eq!(w.new_subaddress(), (0, 13));
        assert_eq!(w.known_subaddresses(), 13, "now it is the highest");
        assert_eq!(w.new_subaddress(), (0, 14));
    }

    /// An index past the scanned range has to widen the range and rewind.
    /// Handing out an address whose payments the scan never looks for
    /// would be worse than a rescan.
    #[test]
    fn an_address_past_the_scanned_range_widens_and_rewinds() {
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            1_000,
        );
        w.scanned = 2_000;
        let edge = w.subaddress_lookahead;
        for i in 1..=edge {
            assert_eq!(w.new_subaddress(), (0, i));
        }
        assert_eq!(w.scanned, 2_000, "inside the range costs no rescan");
        w.new_subaddress();
        assert_eq!(w.scanned, w.restore_height, "past it, the chain is re-read");
        assert_eq!(w.subaddress_lookahead, edge + 1 + SUBADDRESS_LOOKAHEAD);
    }

    /// `/fee` names have to survive both directions: a level chosen by
    /// name is the level the send is built at, and a bare `/fee` has to
    /// land on every level before coming back.
    #[test]
    fn fee_levels_round_trip_and_cycle() {
        for level in FeeLevel::ALL {
            assert_eq!(FeeLevel::from_name(level.name()), Some(level));
        }
        assert_eq!(FeeLevel::from_name("HIGH"), Some(FeeLevel::Elevated));
        assert_eq!(FeeLevel::from_name("unimportant"), Some(FeeLevel::Low));
        assert_eq!(FeeLevel::from_name("free"), None);
        assert_eq!(FeeLevel::default(), FeeLevel::Normal);
        let mut level = FeeLevel::Low;
        let mut seen = vec![level];
        for _ in 0..3 {
            level = level.next();
            seen.push(level);
        }
        assert_eq!(seen, FeeLevel::ALL.to_vec());
        assert_eq!(FeeLevel::Priority.next(), FeeLevel::Low, "wraps");
        assert_eq!(FeeLevel::Priority.priority(), FeePriority::Priority);
    }

    /// A batch is only worth building once every row pays something to
    /// someone new; the totals are what the review screen is built on.
    #[test]
    fn a_batch_is_checked_before_it_is_built() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let wallet = OpenWallet::new(keys, Network::Stagenet, 1);
        let addr = |minor: u32| {
            let s = wallet.address_for(Some((0, minor))).unwrap();
            MoneroAddress::from_str(Network::Stagenet, &s).unwrap()
        };
        let (a, b, c) = (addr(1), addr(2), addr(3));
        let three = [(a, 1_000), (b, 2_000), (c, 4_000)];
        assert_eq!(payment_total(&three), 7_000);
        assert!(check_payments(&three).is_ok());
        // One payment is still just a batch of one.
        assert!(check_payments(&[(a, 5)]).is_ok());
        assert_eq!(payment_total(&[(a, 5)]), 5);
        // Change is what the inputs leave after everyone is paid and the
        // fee is taken — never the fee folded into it.
        let est = fee_estimate(300, payment_total(&three), 10_000, 2);
        assert_eq!(est.total, 7_000);
        assert_eq!(est.change, 2_700);
        assert_eq!(est.total + est.fee + est.change, est.inputs_sum);

        assert!(check_payments(&[]).is_err(), "nobody to pay");
        assert!(check_payments(&[(a, 0)]).is_err(), "zero amount");
        let dup = [(a, 1), (b, 2), (a, 3)];
        assert_eq!(
            check_payments(&dup).unwrap_err(),
            "two rows pay the same address"
        );
    }

    /// The caps an agent lives under: a per-send ceiling, a rolling
    /// daily total over broadcast sends only, and zero meaning refuse
    /// everything. Unset is unlimited — the pre-cap behaviour.
    #[test]
    fn spend_caps_refuse_over_the_limit_and_count_only_broadcasts() {
        let hist_row = |kind: EntryKind, amount: u64, hash: u8, time: u64| HistoryEntry {
            kind,
            height: 0,
            amount,
            tx_hash: [hash; 32],
            label: "spent".to_string(),
            subaddress: None,
            time,
            fee: Some(1),
            hex: None,
            note: None,
        };
        const NOW: u64 = 1_800_000_000;
        // 2 XMR broadcast an hour ago, 1 XMR just outside the window,
        // a receipt inside it, and a duplicate row for the 2 XMR tx
        // (a rescan rebuilding the recorded send) which counts once.
        let history = vec![
            hist_row(EntryKind::Out, 2 * PICO, 1, NOW - 3_600),
            hist_row(EntryKind::Out, 2 * PICO, 1, NOW - 3_600),
            hist_row(EntryKind::Out, PICO, 2, NOW - SPEND_WINDOW_SECS - 1),
            hist_row(EntryKind::In, 5 * PICO, 3, NOW - 60),
            hist_row(EntryKind::Out, 7 * PICO, 4, 0),
        ];

        let none = SpendCaps::default();
        assert!(none.check(9_999 * PICO, &history, NOW).is_ok());
        // 2 XMR + 1 piconero fee from `hist_row`
        assert_eq!(none.sent_in_window(&history, NOW), 2 * PICO + 1);

        // The MCP fail-closed rule: with neither cap set and no explicit
        // uncapped opt-in, env resolution refuses everything. This is
        // the default a freshly spawned server now sees.
        let resolved = SpendCaps::resolve(Ok(None), Ok(None), false).unwrap();
        assert_eq!(resolved.per_send, Some(0));
        assert!(resolved.check(1, &history, NOW).is_err());
        let uncapped = SpendCaps::resolve(Ok(None), Ok(None), true).unwrap();
        assert!(uncapped.fully_unset());
        // A single cap set is honored as-is, no sentinel injected.
        let one = SpendCaps::resolve(Ok(Some(PICO)), Ok(None), false).unwrap();
        assert_eq!(one.per_send, Some(PICO));
        assert!(one.check(PICO, &history, NOW).is_ok());

        // A cap of zero refuses everything, including dust.
        let zero = SpendCaps {
            per_send: Some(0),
            daily: None,
        };
        assert!(zero.check(1, &history, NOW).is_err());
        assert!(zero.check(0, &history, NOW).is_ok());

        // Per-send: at the cap passes, one piconero over refuses and
        // the refusal names the variable.
        let per = SpendCaps {
            per_send: Some(PICO),
            daily: None,
        };
        assert!(per.check(PICO, &history, NOW).is_ok());
        let refused = per.check(PICO + 1, &history, NOW).unwrap_err();
        assert!(refused.contains("XMRTUI_MAX_SEND"), "{refused}");

        // Daily: 2 XMR + 1 piconero fee already sent leaves room for
        // PICO - 1 under a 3 XMR cap; a refused send adds nothing to
        // history, so it cannot eat the allowance either.
        let daily = SpendCaps {
            per_send: None,
            daily: Some(3 * PICO),
        };
        assert!(daily.check(PICO - 1, &history, NOW).is_ok());
        assert!(daily.check(PICO, &history, NOW).is_err());
        let refused = daily.check(2 * PICO, &history, NOW).unwrap_err();
        assert!(refused.contains("XMRTUI_DAILY_CAP"), "{refused}");
    }

    /// A sweep has to pay out exactly what the inputs leave after the
    /// fee: one piconero left over is a change output nobody asked for,
    /// and one piconero too much is a rejected transaction. The dust
    /// filter and the 10% fee guard are part of the same arithmetic.
    #[test]
    fn a_sweep_leaves_nothing_behind() {
        // Nothing left over, every time: amount and fee close the inputs.
        for (inputs, fee) in [(100_000u64, 300u64), (2_000_000_000, 1_400_000), (7, 6)] {
            let amount = swept_total(inputs, fee).unwrap();
            assert_eq!(amount + fee, inputs);
        }
        // A fee that eats the wallet has no amount to send.
        assert_eq!(swept_total(300, 300), None);
        assert_eq!(swept_total(299, 300), None);

        // Ten percent over the quote is the line; a tenth itself is
        // still a fee that was quoted.
        assert!(sweep_fee_sane(1_000, 1_000));
        assert!(sweep_fee_sane(1_000, 1_100));
        assert!(!sweep_fee_sane(1_000, 1_101));
        assert!(!sweep_fee_sane(1_000, 2_000));

        // The dust bound excludes outputs above it, and the 10-block
        // lock excludes outputs that are too young to spend — a bound of
        // zero would sweep nothing, not everything.
        assert!(sweep_takes(1_000, 100, false, false, 200, None));
        assert!(sweep_takes(1_000, 100, false, false, 200, Some(1_000)));
        assert!(!sweep_takes(1_001, 100, false, false, 200, Some(1_000)));
        assert!(
            !sweep_takes(1_000, 195, false, false, 200, Some(1_000)),
            "young"
        );
        assert!(
            sweep_takes(1_000, 190, false, false, 200, None),
            "10 blocks old"
        );
        assert!(
            !sweep_takes(1_000, 100, true, false, 200, None),
            "already spent"
        );
        // Frozen is a deliberate exclusion, like spent: no bound or age
        // makes a frozen output eligible again.
        assert!(!sweep_takes(1_000, 100, false, true, 200, None));
        assert!(!sweep_takes(1_000, 100, false, true, 200, Some(10_000)));
    }

    /// A sent transaction keeps the fee it paid and its own raw bytes
    /// across a save/open; an incoming payment has neither, and must not
    /// come back with a zero fee presented as a fact.
    #[test]
    fn a_sent_transaction_keeps_its_fee_and_hex() {
        let dir = std::env::temp_dir().join(format!("xmrtui-sent-{}", std::process::id()));
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("s.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        w.history.push(HistoryEntry {
            kind: EntryKind::In,
            height: 1_000_002,
            amount: 5,
            tx_hash: [1; 32],
            label: "received".to_string(),
            subaddress: None,
            time: 0,
            fee: None,
            hex: None,
            note: None,
        });
        w.history.push(HistoryEntry {
            kind: EntryKind::Out,
            height: 1_000_003,
            amount: 5,
            tx_hash: [2; 32],
            label: "sent".to_string(),
            subaddress: None,
            time: 0,
            fee: Some(30_000_000),
            hex: Some("deadbeef".to_string()),
            note: None,
        });
        save(&w).expect("save");
        let opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.history[0].fee, None);
        assert_eq!(opened.history[0].hex, None);
        assert_eq!(opened.history[1].fee, Some(30_000_000));
        assert_eq!(opened.history[1].hex.as_deref(), Some("deadbeef"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A send recorded at broadcast is pending (height 0) until a block
    /// names its hash. The tip it was built against is not evidence, so
    /// nothing else may confirm it — and a pending row has no block to
    /// date, so the time backfill must skip it.
    #[test]
    fn a_pending_send_confirms_only_on_its_own_hash() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.history.push(HistoryEntry {
            kind: EntryKind::Out,
            height: 0,
            amount: 5,
            tx_hash: [7; 32],
            label: "sent to 4AdUndXh".to_string(),
            subaddress: None,
            time: 0,
            fee: Some(30_000_000),
            hex: Some("deadbeef".to_string()),
            note: None,
        });
        assert!(
            w.heights_needing_time(8).is_empty(),
            "a pending send has no block to ask for a time"
        );
        assert_eq!(
            w.confirm_pending(&[[8; 32]], 1_000_010, 1_700_000_000),
            0,
            "another transaction is not this one"
        );
        assert_eq!(w.history[0].height, 0);
        assert_eq!(w.confirm_pending(&[[7; 32]], 1_000_010, 1_700_000_000), 1);
        assert_eq!(w.history[0].height, 1_000_010);
        assert_eq!(w.history[0].time, 1_700_000_000);
        assert_eq!(
            w.confirm_pending(&[[7; 32]], 1_000_020, 1),
            0,
            "a confirmed entry is not moved a second time"
        );
        assert_eq!(w.history[0].height, 1_000_010);
    }

    /// A note is the one field the chain cannot fill in, so it has to
    /// survive a save/open exactly as typed, and clearing it has to be a
    /// change the file records rather than a value that lingers.
    #[test]
    fn a_note_survives_a_save_and_clears() {
        let dir = std::env::temp_dir().join(format!("xmrtui-note-{}", std::process::id()));
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("n.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        w.history.push(HistoryEntry {
            kind: EntryKind::In,
            height: 1_000_002,
            amount: 5,
            tx_hash: [9; 32],
            label: "received".to_string(),
            subaddress: None,
            time: 0,
            fee: None,
            hex: None,
            note: None,
        });
        let hash = hex::encode([9u8; 32]);
        assert!(w.set_note(&hash, "  rent, march  "), "found by hash");
        assert_eq!(w.history[0].note.as_deref(), Some("rent, march"));
        assert_eq!(
            w.history[0].label, "received",
            "a note leaves the wallet's own label alone"
        );
        assert!(!w.set_note("00", "nope"), "short hash is not a lookup");
        assert!(!w.set_note(&hex::encode([8u8; 32]), "nope"), "unknown tx");

        save(&w).expect("save");
        let mut opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.history[0].note.as_deref(), Some("rent, march"));

        assert!(opened.set_note(&hash, "   "), "blank clears");
        assert_eq!(opened.history[0].note, None);
        save(&opened).expect("save");
        let cleared = open(&w.file, "pw", None).expect("open");
        assert_eq!(cleared.history[0].note, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The cap is characters: a note of multi-byte characters is cut
    /// between characters, never inside one.
    #[test]
    fn a_note_is_capped_without_splitting_characters() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.history.push(HistoryEntry {
            kind: EntryKind::In,
            height: 1_000_002,
            amount: 5,
            tx_hash: [4; 32],
            label: "received".to_string(),
            subaddress: None,
            time: 0,
            fee: None,
            hex: None,
            note: None,
        });
        assert!(w.set_note(&hex::encode([4u8; 32]), &"é".repeat(NOTE_MAX + 50)));
        let note = w.history[0].note.as_deref().expect("note");
        assert_eq!(note.chars().count(), NOTE_MAX);
        assert!(note.chars().all(|c| c == 'é'));
    }

    /// The export is for accounting: exact header, RFC 4180 quoting, an
    /// empty fee and an empty time when the wallet does not know them,
    /// and nothing invented to fill the holes.
    #[test]
    fn a_csv_export_quotes_and_leaves_unknown_fields_empty() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        assert_eq!(
            export_csv(&w),
            "direction,amount_xmr,fee_xmr,height,time_utc,txid,subaddress,note\n",
            "an empty history is the header, not an empty file"
        );

        w.history.push(HistoryEntry {
            kind: EntryKind::In,
            height: 2_845_098,
            amount: 2_500_000_000_000,
            tx_hash: [1; 32],
            label: "received".to_string(),
            subaddress: None,
            time: 0,
            fee: None,
            hex: None,
            note: None,
        });
        w.history.push(HistoryEntry {
            kind: EntryKind::Out,
            height: 2_840_010,
            amount: 500_000_000_000,
            tx_hash: [2; 32],
            label: "sent".to_string(),
            subaddress: Some((0, 3)),
            time: 1_700_000_000,
            fee: Some(30_000_000),
            hex: None,
            note: Some("rent, \"march\"".to_string()),
        });
        let csv = export_csv(&w);
        let mut lines = csv.lines();
        assert_eq!(
            lines.next(),
            Some("direction,amount_xmr,fee_xmr,height,time_utc,txid,subaddress,note")
        );
        let incoming = format!(
            "in,2.500000000000,,2845098,,{},main,",
            hex::encode([1u8; 32])
        );
        assert_eq!(
            lines.next(),
            Some(incoming.as_str()),
            "unknown fee and time are empty, and main is named"
        );
        let outgoing = format!(
            "out,0.500000000000,0.000030000000,2840010,2023-11-14T22:13:20Z,{},0/3,\"rent, \"\"march\"\"\"",
            hex::encode([2u8; 32])
        );
        assert_eq!(
            lines.next(),
            Some(outgoing.as_str()),
            "a comma and a quote force quoting, quotes doubled"
        );
        assert_eq!(lines.next(), None);
    }

    /// Block times survive a save/open, and a file that has none is dated
    /// by the backfill rather than rendered as 1970.
    #[test]
    fn history_times_survive_a_save_and_can_be_backfilled() {
        let dir = std::env::temp_dir().join(format!("xmrtui-times-{}", std::process::id()));
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.file = dir.join("t.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        for (i, (kind, height, time)) in [
            (EntryKind::In, 1_000_002u64, 1_700_000_000u64),
            (EntryKind::Out, 1_000_003, 1_699_900_000),
        ]
        .into_iter()
        .enumerate()
        {
            w.history.push(HistoryEntry {
                kind,
                height,
                amount: 5,
                tx_hash: [i as u8 + 1; 32],
                label: "x".to_string(),
                subaddress: None,
                time,
                fee: None,
                hex: None,
                note: None,
            });
        }
        save(&w).expect("save");
        let mut opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.history[0].time, 1_700_000_000);
        assert_eq!(opened.history[1].time, 1_699_900_000);

        // A file written before times were kept: nothing is invented, and
        // the backfill dates each distinct height once.
        for h in &mut opened.history {
            h.time = 0;
        }
        save(&opened).expect("save");
        let mut opened = open(&w.file, "pw", None).expect("open");
        assert_eq!(opened.history[0].time, 0);
        assert_eq!(opened.heights_needing_time(8), vec![1_000_002, 1_000_003]);
        assert_eq!(opened.heights_needing_time(1), vec![1_000_002]);
        assert_eq!(opened.apply_times(&[(1_000_002, 11), (1_000_003, 22)]), 2);
        assert_eq!(opened.history[1].time, 22);
        assert!(opened.heights_needing_time(8).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `/rescan` moves the cursor and drops a restore hint, so the next
    /// batch starts from the height the user picked.
    #[test]
    fn rescanning_from_a_height_restarts_the_scan() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.scanned = 1_100_000;
        w.fast = Some(FastScan {
            lo: 1_190_000,
            done: 1_200_000,
        });
        w.start_hint = "2026-01-29".to_string();
        w.start_at_tip = true;
        w.rescan_from(1_050_000);
        assert_eq!(w.restore_height, 1_050_000);
        assert_eq!(w.scanned, 1_050_000);
        assert_eq!(w.fast, None);
        assert!(w.start_hint.is_empty(), "the hint cannot outlive a rescan");
        assert!(!w.start_at_tip);
        // Tip close enough that no near-tip pass opens: the very next
        // batch comes from the chosen height.
        let plan = next_batch(&w, 1_051_000, 500);
        assert_eq!(plan.phase, ScanPhase::Plain);
        assert_eq!(plan.from, 1_050_000);
    }

    /// A batch planned before a rescan belongs to the old cursor, and
    /// applying it would skip the blocks between the two heights.
    #[test]
    fn a_batch_planned_before_a_rescan_is_dropped() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 1_000_000);
        w.scanned = 1_100_000;
        let tip = 1_200_000;
        let plan = next_batch(&w, tip, 500);
        let fetched = FetchedBatch {
            to: plan.from,
            blocks: vec![],
        };
        // The user picks an earlier height while that batch is in flight.
        w.rescan_from(1_050_000);
        let step = apply_batch(&mut w, plan, fetched, tip).expect("apply");
        assert!(step.stale, "the batch is not applied");
        assert_eq!(step.new_outputs, 0);
        assert_eq!(w.scanned, 1_050_000, "the rescan's cursor is kept");
        // A plan made after the rescan applies normally.
        let plan = next_batch(&w, tip, 500);
        let fetched = FetchedBatch {
            to: plan.from,
            blocks: vec![],
        };
        let step = apply_batch(&mut w, plan, fetched, tip).expect("apply");
        assert!(!step.stale);
    }

    /// wallet2 keeps `SUBADDRESS_LOOKAHEAD` minors clear of the highest
    /// index it has seen; the same rule keeps a wallet handing out deposit
    /// addresses from going blind at the 200th.
    #[test]
    fn the_scanned_range_grows_past_used_subaddresses() {
        // Comfortably inside the range: nothing to do.
        assert_eq!(widened_range(0, 150, 50, 200), None);
        assert_eq!(widened_range(3, 40, 50, 200), None);
        // An address on the last minor keeps a full lookahead of room.
        assert_eq!(widened_range(0, 199, 50, 200), Some((50, 400)));
        // An account at the edge widens the account range too.
        assert_eq!(widened_range(49, 0, 50, 200), Some((100, 200)));
        // Both at once.
        assert_eq!(widened_range(49, 200, 50, 200), Some((100, 401)));
        // And it cannot overflow on a corrupt index.
        assert_eq!(
            widened_range(u32::MAX, u32::MAX, u32::MAX, u32::MAX),
            Some((u32::MAX, u32::MAX))
        );
    }

    /// Registering is idempotent and only derives what is new, so the
    /// first batch of a session pays for the range once.
    #[test]
    fn registering_a_range_derives_only_what_is_new() {
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut scanner = Scanner::new(keys.view_pair());
        assert!(register_subaddresses(&mut scanner, (0, 0), 2, 3));
        assert!(!register_subaddresses(&mut scanner, (2, 3), 2, 3));
        assert!(!register_subaddresses(&mut scanner, (2, 3), 1, 1));
        assert!(register_subaddresses(&mut scanner, (2, 3), 3, 4));
    }

    /// One live process per wallet file: a terminal that dies must not
    /// leave an invisible scanner fighting the next launch over the same
    /// checkpoint.
    #[test]
    fn one_live_process_per_wallet_file() {
        let dir = tmp_dir("lock");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Stagenet, 0);
        w.file = dir.join("held.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        save(&w).expect("save");
        let first = open_locked(&w.file, "pw", None).expect("first holder");
        let err = match open_locked(&w.file, "pw", None) {
            Ok(_) => panic!("a second handle must be refused"),
            Err(e) => e,
        };
        assert!(err.contains("another xmrtui process"), "{err}");
        assert!(
            err.contains(&std::process::id().to_string()),
            "names the holder: {err}"
        );
        drop(first);
        open_locked(&w.file, "pw", None).expect("released with the holder");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "xmrtui-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ))
    }

    /// The restore field takes what a person actually knows. A height is
    /// usable immediately; a date or txid is only a hint until a daemon
    /// answers, and neither may be mistaken for the other.
    #[test]
    fn restore_field_parses_height_date_and_txid() {
        assert_eq!(
            parse_restore_start(" 3100000 "),
            Ok(RestoreStart::Height(3_100_000))
        );
        assert_eq!(parse_restore_start("0"), Ok(RestoreStart::Height(0)));
        assert_eq!(
            parse_restore_start("2021-05-04"),
            Ok(RestoreStart::Hint(StartHint::Date(1_620_086_400)))
        );
        assert_eq!(
            parse_restore_start("2021/05/04"),
            parse_restore_start("2021-05-04")
        );
        let txid = "ab".repeat(32);
        assert_eq!(
            parse_restore_start(&txid),
            Ok(RestoreStart::Hint(StartHint::Txid([0xab; 32])))
        );
        // Hex case is not a different transaction.
        assert_eq!(
            parse_restore_start(&txid.to_uppercase()),
            parse_restore_start(&txid)
        );
        for bad in ["", "soon", "2021-02-30", "2021-13-01", "1860-01-01", "12ab"] {
            assert!(parse_restore_start(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn date_to_unix_is_utc_midnight() {
        assert_eq!(date_to_unix("1970-01-01"), Some(0));
        assert_eq!(date_to_unix("2000-01-01"), Some(946_684_800));
        assert_eq!(date_to_unix("2024-02-29"), Some(1_709_164_800));
        assert_eq!(date_to_unix("2023-02-29"), None, "2023 is not a leap year");
        assert_eq!(date_to_unix("2021-05"), Some(1_619_827_200), "01 May");
        assert_eq!(date_to_unix("2021"), Some(1_609_459_200), "01 Jan");
    }

    /// The index is the only free source: it must keep the earliest
    /// receive, stay per-address, and not be poisoned by a bad line.
    #[test]
    fn restore_index_remembers_the_earliest_receive() {
        let dir = tmp_dir("index");
        let path = dir.join("restore-index");
        let a = VECTOR_ADDRESS;
        let b = "44AFFq5kSiGBoZ4NMDwYtN18obc8AemS33DBLWs3H7otXft3XjrpDtQGv7SqSsaBYBb98uNbr2VBBEt7f2wfn3RVGQBEP3A";
        assert_eq!(indexed_restore_height_in(&path, a), None, "no index yet");
        remember_restore_height_in(&path, a, 2_500_000).expect("write index");
        assert_eq!(indexed_restore_height_in(&path, a), Some(2_500_000));
        // A later receive must never move the start forward...
        remember_restore_height_in(&path, a, 2_600_000).expect("merge");
        assert_eq!(indexed_restore_height_in(&path, a), Some(2_500_000));
        // ...but an earlier one is new information.
        remember_restore_height_in(&path, a, 2_400_000).expect("merge");
        assert_eq!(indexed_restore_height_in(&path, a), Some(2_400_000));
        assert_eq!(indexed_restore_height_in(&path, b), None, "per address");
        remember_restore_height_in(&path, b, 1_000_000).expect("write index");
        // A hand-edited or truncated line must not hide the valid ones.
        let body = std::fs::read_to_string(&path).expect("read index");
        std::fs::write(&path, format!("garbage\nzzzz 1_000\n{body}")).expect("corrupt index");
        assert_eq!(indexed_restore_height_in(&path, a), Some(2_400_000));
        assert_eq!(indexed_restore_height_in(&path, b), Some(1_000_000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A wallet restored by date or txid is saved before any daemon is
    /// reachable, so the hint has to survive the file and clear once the
    /// height is known.
    #[test]
    fn pending_restore_hint_survives_save_open() {
        let dir = tmp_dir("hint");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Mainnet, 0);
        w.file = dir.join("hinted.xmrw");
        w.password = Zeroizing::new("hint-pw".to_string());
        w.start_hint = "2021-05-04".to_string();
        save(&w).expect("save hinted wallet");
        let mut opened = open(&w.file, "hint-pw", None).expect("open hinted wallet");
        assert_eq!(opened.start_hint, "2021-05-04");
        assert_eq!(opened.scanned, 0, "no height until the daemon answers");
        opened.start_hint.clear();
        opened.restore_height = 1_620_000;
        opened.scanned = 1_620_000;
        save(&opened).expect("save resolved wallet");
        let reopened = open(&opened.file, "hint-pw", None).expect("reopen");
        assert_eq!(reopened.start_hint, "");
        assert_eq!(reopened.restore_height, 1_620_000);
        let _ = std::fs::remove_dir_all(&dir);
    }
