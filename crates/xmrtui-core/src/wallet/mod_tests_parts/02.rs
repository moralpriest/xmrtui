
    /// A wallet generated here has nothing to find in any block that
    /// already exists, and no tip exists to compare against before a
    /// daemon answers. Both halves have to survive the file, or the first
    /// scan quietly starts at genesis again.
    #[test]
    fn new_wallet_starts_at_tip_not_genesis() {
        let w = OpenWallet::new_at_tip(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Mainnet,
            3_000_000,
        );
        assert_eq!(w.restore_height, 3_000_001, "first block after the tip");
        assert_eq!(w.scanned, 3_000_001, "nothing to scan yet");
        assert!(!w.start_at_tip, "the height is already known");

        let dir = tmp_dir("newtip");
        let mut w = OpenWallet::new_at_tip(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Mainnet,
            0,
        );
        assert!(
            w.start_at_tip,
            "no tip yet: the intent travels with the file"
        );
        assert_eq!(w.scanned, 0);
        w.file = dir.join("fresh.xmrw");
        w.password = Zeroizing::new("fresh-pw".to_string());
        save(&w).expect("save fresh wallet");
        let mut opened = open(&w.file, "fresh-pw", None).expect("open fresh wallet");
        assert!(opened.start_at_tip, "flag survives the file");
        // Applied at first connect, then never again.
        opened.restore_height = 3_000_001;
        opened.scanned = 3_000_001;
        opened.start_at_tip = false;
        save(&opened).expect("save applied wallet");
        let reopened = open(&opened.file, "fresh-pw", None).expect("reopen");
        assert!(!reopened.start_at_tip, "cleared once applied");
        assert_eq!(reopened.restore_height, 3_000_001);
        assert_eq!(reopened.scanned, 3_000_001);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Drive the planner the way `sync_once` does, without a daemon:
    /// returns the ranges scanned, in order, and the final state.
    fn drive(
        restore: u64,
        tip: u64,
        batch: u64,
    ) -> (Vec<(ScanPhase, u64, u64)>, u64, Option<FastScan>) {
        let (mut scanned, mut fast) = (restore, None);
        let mut done = vec![];
        for _ in 0..1_000_000 {
            let plan = scan_plan(restore, scanned, fast, tip, batch);
            let to = plan.from + plan.count;
            if plan.count > 0 {
                done.push((plan.phase, plan.from, to));
            }
            let (nf, ns) = apply_scan(plan.fast, scanned, plan.phase, to);
            fast = nf;
            scanned = ns;
            if fast.is_none() && scanned > tip {
                break;
            }
        }
        (done, scanned, fast)
    }

    /// The whole point: a restore with no birthday looks near the tip
    /// first, so a recent deposit shows up in seconds instead of days.
    #[test]
    fn two_phase_scan_starts_in_the_recent_window() {
        let tip = 3_000_000;
        let plan = scan_plan(0, 0, None, tip, 25);
        let lo = tip - FAST_WINDOW;
        assert_eq!(plan.phase, ScanPhase::Recent);
        assert_eq!(plan.fast, Some(FastScan { lo, done: lo }));
        assert_eq!((plan.from, plan.count), (lo, 25));
        // Provisional until the two regions meet: the balance may be
        // missing old outputs, and their spends cannot be matched yet.
        let (fast, scanned) = apply_scan(plan.fast, 0, plan.phase, lo + 25);
        assert!(fast.is_some_and(|f| scanned < f.lo));
    }

    /// Every block from the restore height to the tip is scanned exactly
    /// once: the window is not a shortcut that leaves a hole behind.
    #[test]
    fn two_phase_scan_covers_the_chain_once() {
        let (restore, tip, batch) = (1_000u64, 60_000u64, 7u64);
        let (steps, scanned, fast) = drive(restore, tip, batch);
        assert!(fast.is_none(), "the window is joined at the end");
        assert_eq!(scanned, tip + 1);

        let mut covered = vec![0u32; (tip + 1 - restore) as usize];
        for (phase, from, to) in &steps {
            assert!(
                from >= &restore && to <= &(tip + 1),
                "{phase:?} {from}..{to} out of range"
            );
            for h in *from..*to {
                covered[(h - restore) as usize] += 1;
            }
        }
        assert!(
            covered.iter().all(|&n| n == 1),
            "a block was skipped or rescanned"
        );

        // The window is filled before the backfill touches the gap.
        let first_backfill = steps
            .iter()
            .position(|(p, _, _)| *p == ScanPhase::Backfill)
            .expect("a backfill happens");
        let window = tip - FAST_WINDOW;
        assert!(steps[..first_backfill]
            .iter()
            .all(|(_, _, to)| *to <= tip + 1));
        assert!(steps[first_backfill..]
            .iter()
            .all(|(_, from, _)| *from >= restore));
        assert!(steps[..first_backfill]
            .iter()
            .any(|(_, from, _)| *from >= window));
    }

    /// A wallet generated here starts after the tip, so there is no gap
    /// to skip and the scan stays a single cursor.
    #[test]
    fn new_wallet_at_tip_has_no_two_phase() {
        let tip = 3_000_000;
        let plan = scan_plan(tip + 1, tip + 1, None, tip, 25);
        assert_eq!(plan.phase, ScanPhase::Plain);
        assert_eq!(plan.fast, None);
        assert_eq!(plan.count, 0, "nothing at or below the tip can be ours");
    }

    /// A cursor already inside the window must not be dragged backwards
    /// to rescan it: an older wallet catching up after a year offline.
    #[test]
    fn cursor_inside_the_window_is_not_rescanned() {
        let tip = 3_000_000;
        let scanned = tip - 1_000;
        let plan = scan_plan(0, scanned, None, tip, 25);
        assert_eq!(plan.phase, ScanPhase::Plain);
        assert_eq!(plan.from, scanned);
    }

    /// The near-tip pass, the gap and the join all survive the file, so
    /// quitting mid-backfill resumes instead of restarting.
    #[test]
    fn two_phase_state_survives_the_file() {
        let dir = tmp_dir("twophase");
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Mainnet,
            0,
        );
        w.scanned = 40_000;
        w.fast = Some(FastScan {
            lo: 2_950_000,
            done: 2_951_200,
        });
        assert!(w.is_partial());
        // The window is still short of the tip, so it is topped up first.
        assert_eq!(w.phase(3_000_000), ScanPhase::Recent);
        assert_eq!(w.scan_progress(3_000_000), (41_200, 3_000_001));
        assert_eq!(w.phase_progress(3_000_000), (1_200, 50_001));
        w.fast = Some(FastScan {
            lo: 2_950_000,
            done: 3_000_001,
        });
        assert_eq!(w.phase(3_000_000), ScanPhase::Backfill);
        assert_eq!(w.phase_progress(3_000_000), (40_000, 2_950_000));
        w.file = dir.join("partial.xmrw");
        w.password = Zeroizing::new("partial-pw".to_string());
        save(&w).expect("save");

        let opened = open(&w.file, "partial-pw", None).expect("open");
        assert_eq!(opened.fast, w.fast);
        assert_eq!(opened.scanned, 40_000);
        assert!(opened.is_partial());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A node that only accepts single JSON-RPC objects (Cuprate answers a
    /// batch with a plain-text 400) must still be connectable. `MoneroDaemon
    /// ::new` probes `/json_rpc` with a batch and fails the whole connection
    /// when the reply isn't JSON; the vendored transport answers that probe as
    /// "batches unsupported" instead. This is the difference between `/local`
    /// being usable and every connect ending in "invalid node".
    #[tokio::test]
    async fn a_node_that_rejects_batch_requests_still_connects() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let body = "Failed to deserialize the JSON body into the target type: \
                                invalid type: sequence, expected struct Request";
                    let _ = sock
                        .write_all(
                            format!(
                                "HTTP/1.1 400 Bad Request\r\ncontent-type: text/plain\r\n\
                                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await;
                });
            }
        });

        let daemon = SimpleRequestTransport::new(format!("http://{addr}")).await;
        assert!(
            daemon.is_ok(),
            "a batch-only failure must not refuse the node: {:?}",
            daemon.err()
        );
    }

    /// Cuprate's axum JSON extractor rejects a body without a JSON
    /// `Content-Type` (415), which broke block 0 and every fallback route
    /// while monerod accepted the same headerless request.
    #[tokio::test]
    async fn json_rpc_requests_declare_their_content_type() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (seen, mut headers) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let seen = seen.clone();
                tokio::spawn(async move {
                    // Keep-alive: the client may put both calls on this
                    // connection, so read requests until it goes away.
                    let mut pending: Vec<u8> = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        let (end, len) = loop {
                            if let Some(end) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
                                let head =
                                    String::from_utf8_lossy(&pending[..end]).to_ascii_lowercase();
                                let len = head
                                    .lines()
                                    .find_map(|l| l.strip_prefix("content-length:"))
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                                    .unwrap_or(0);
                                if pending.len() >= end + 4 + len {
                                    break (end, len);
                                }
                            }
                            let n = sock.read(&mut chunk).await.unwrap_or(0);
                            if n == 0 {
                                return;
                            }
                            pending.extend_from_slice(&chunk[..n]);
                        };
                        let request: Vec<u8> = pending.drain(..end + 4 + len).collect();
                        let head = String::from_utf8_lossy(&request).to_string();
                        let is_batch = head
                            .split_once("\r\n\r\n")
                            .is_some_and(|(_, body)| body.trim_start().starts_with('['));
                        let json = head
                            .to_ascii_lowercase()
                            .contains("content-type: application/json");
                        let _ = seen.send(json);
                        let body = if is_batch {
                            // What the vendored transport answers for a node
                            // that refuses the batch probe.
                            r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32700,"message":"Parse error"}}"#
                        } else {
                            r#"{"jsonrpc":"2.0","id":0,"result":"418015bb9ae982a1975da7d79277c2705727a56894ba0fb246adaabb1f4632e3"}"#
                        };
                        let _ = sock
                            .write_all(
                                format!(
                                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                                     content-length: {}\r\n\r\n{body}",
                                    body.len()
                                )
                                .as_bytes(),
                            )
                            .await;
                    }
                });
            }
        });

        let daemon = SimpleRequestTransport::new(format!("http://{addr}"))
            .await
            .unwrap();
        daemon
            .json_rpc_call("on_get_block_hash", Some("[0]".to_owned()), 0)
            .await
            .unwrap();

        // The batch probe and the single call both carry the header.
        assert_eq!(headers.recv().await, Some(true), "batch probe");
        assert_eq!(headers.recv().await, Some(true), "single call");
    }

    /// The timestamp search is where a silently-late answer would hide
    /// funds, so pin it against a synthetic 120s-block chain.
    #[tokio::test]
    async fn height_search_finds_first_block_at_or_after_timestamp() {
        const GENESIS: u64 = 1_600_000_000;
        const TIP: u64 = 1_000;
        for target in [0u64, 1, 5, 119, 120, 121, 601, 120_000] {
            let want = if target <= GENESIS {
                0
            } else {
                (target - GENESIS).div_ceil(120)
            };
            let got = search_height(TIP, target, |h| async move {
                Ok::<u64, String>(GENESIS + h * 120)
            })
            .await
            .unwrap();
            assert_eq!(got, want.min(TIP), "timestamp {target}");
        }
    }

    /// Live: both daemon-backed sources against real chain data. A height
    /// from a timestamp must land on that block (or the one before it,
    /// same-second blocks), and a txid must come back with its own block.
    #[tokio::test]
    #[ignore]
    async fn live_restore_height_sources() {
        use monero_wallet::interface::{ProvidesBlockchainMeta, ProvidesUnvalidatedBlockchain};
        use std::time::Duration;
        let mut daemon = None;
        let mut url = String::new();
        for r in crate::nodes::for_network_idx(0) {
            if r.label == "localhost" {
                continue;
            }
            let candidate = r.url();
            if let Ok(Ok(d)) = tokio::time::timeout(
                Duration::from_secs(10),
                SimpleRequestTransport::new(candidate.clone()),
            )
            .await
            {
                daemon = Some(d);
                url = candidate;
                break;
            }
        }
        let daemon = daemon.expect("no reachable node");
        let tip = daemon.latest_block_number().await.expect("tip") as u64;
        let probe = tip.saturating_sub(1_000);
        let block = ProvidesUnvalidatedBlockchain::block_by_number(&daemon, probe as usize)
            .await
            .expect("block");
        let ts = block.header.timestamp;
        let h = height_for_timestamp(&url, tip, ts).await.expect("height");
        assert!(
            h <= probe && probe - h < 5,
            "{url}: timestamp {ts} -> {h}, block {probe}"
        );
        match block.transactions.first() {
            Some(txid) => {
                let got = height_of_transaction(&url, &hex::encode(txid))
                    .await
                    .expect("txid height");
                assert_eq!(got, probe, "{url}: txid in block {probe}");
                println!("OK   {url} ts {ts} -> {h}, txid -> {got}");
            }
            None => println!("SKIP {url}: block {probe} has no non-miner tx"),
        }

        // The whole hint path as the UI drives it: a date typed at restore
        // time, saved before any daemon exists, then resolved after the
        // wallet is reopened — the height must land in 2021.
        let dir = tmp_dir("live-hint");
        let keys = Keys::from_seed_words(VECTOR_WORDS).unwrap();
        let mut w = OpenWallet::new(keys, Network::Mainnet, 0);
        w.file = dir.join("hinted.xmrw");
        w.password = Zeroizing::new("pw".to_string());
        w.start_hint = "2021-05-04".to_string();
        save(&w).expect("save hinted");
        let mut w = open(&w.file, "pw", Some(Network::Mainnet)).expect("open hinted");
        assert_eq!(w.scanned, 0);
        let h = resolve_restore_start(&url, &w.start_hint, tip)
            .await
            .expect("resolve date");
        assert!(
            (2_300_000..2_400_000).contains(&h),
            "{url}: 2021-05-04 -> {h}"
        );
        w.restore_height = h;
        w.scanned = h;
        w.start_hint.clear();
        save(&w).expect("save resolved");
        let again = open(&w.file, "pw", None).expect("reopen");
        assert_eq!(again.scanned, h);
        assert!(again.start_hint.is_empty(), "hint must clear once resolved");
        println!("OK   {url} 2021-05-04 -> {h} (saved, reopened)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Live health map of every curated remote: transport, tip, and the
    /// exact block-fetch step `scan_batch` starts with. Run explicitly:
    /// `cargo test -p xmrtui-core -- --ignored live_ --nocapture`.
    /// Skipped otherwise: needs network and public RPCs.
    #[tokio::test]
    #[ignore]
    async fn live_scannable_block_probe() {
        use monero_wallet::interface::{ProvidesBlockchainMeta, ProvidesUnvalidatedBlockchain};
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
                let block = ProvidesUnvalidatedBlockchain::block_by_number(
                    &daemon,
                    tip.saturating_sub(2) as usize,
                )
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
    /// `sync_once` (the exact call `scan_loop` makes), assert the scan
    /// position advances. Run explicitly with `-- --ignored live_`.
    #[tokio::test]
    #[ignore]
    async fn live_scan_batch_advances() {
        use monero_wallet::interface::ProvidesBlockchainMeta;
        use std::time::Duration;
        let url = "http://xmr-node.cakewallet.com:18081".to_string();
        let daemon =
            SimpleRequestTransport::with_custom_timeout(url.clone(), Duration::from_secs(10))
                .await
                .expect("transport");
        let tip = daemon.latest_block_number().await.expect("tip") as u64;
        let (keys, _) = Keys::generate_mnemonic();
        let mut w = OpenWallet::new(keys, Network::Mainnet, tip.saturating_sub(12));
        let lanes = FetchLanes::connect(&url, daemon.clone(), FETCH_LANES - 1).await;
        let step =
            tokio::time::timeout(Duration::from_secs(120), sync_once(&lanes, &mut w, tip, 10))
                .await
                .expect("batch timeout")
                .expect("sync_once");
        assert!(w.scanned >= tip.saturating_sub(2), "scanned {}", w.scanned);
        assert!(!w.is_partial(), "a 12-block catch-up needs no window");
        println!("scanned to {} (+{} outputs)", step.to, step.new_outputs);
    }

    /// Live: the RingCT output index we advance ourselves must match what
    /// the daemon reports per block, or scanned outputs are stored at the
    /// wrong place on the chain. Run explicitly with
    /// `cargo test -p xmrtui-core -- --ignored live_output_index --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn live_output_index_matches_daemon() {
        use monero_wallet::interface::ProvidesBlockchainMeta;
        use std::time::Duration;
        let url = "http://xmr-node.cakewallet.com:18081".to_string();
        let daemon =
            SimpleRequestTransport::with_custom_timeout(url.clone(), Duration::from_secs(15))
                .await
                .expect("transport");
        let tip = daemon.latest_block_number().await.expect("tip") as u64;
        let from = tip.saturating_sub(15);
        let blocks = fetch_chunk(
            &daemon,
            from,
            tip,
            &std::sync::atomic::AtomicBool::new(true),
        )
        .await
        .expect("chunk");
        assert_eq!(blocks.len() as u64, tip - from + 1);
        for (i, scannable) in blocks.iter().enumerate() {
            // Ask the daemon directly for the block's first RingCT output:
            // the miner transaction, then the block's transactions in order.
            let miner = scannable.block.miner_transaction();
            let miner_is_ringct = !matches!(miner, Transaction::V1 { .. });
            let mut expected = None;
            if miner_is_ringct && !miner.prefix().outputs.is_empty() {
                expected = Some(
                    ProvidesUnvalidatedOutputs::output_indexes(&daemon, miner.hash())
                        .await
                        .expect("miner indexes")[0],
                );
            } else {
                for (hash, tx) in scannable
                    .block
                    .transactions
                    .iter()
                    .zip(&scannable.transactions)
                {
                    if matches!(tx, Transaction::V1 { .. }) || tx.prefix().outputs.is_empty() {
                        continue;
                    }
                    expected = Some(
                        ProvidesUnvalidatedOutputs::output_indexes(&daemon, *hash)
                            .await
                            .expect("indexes")[0],
                    );
                    break;
                }
            }
            assert_eq!(
                scannable.output_index_for_first_ringct_output,
                expected,
                "block {} of {} ({from}..={tip}, position {i})",
                scannable.block.number(),
                tip + 1
            );
        }
        println!("OK   {url} {from}..={tip}: derived indexes match get_o_indexes");
    }

    #[test]
    fn list_wallets_sorted_xmrw_only() {
        let dir = std::env::temp_dir().join(format!("xmrtui-list-test-{}", std::process::id()));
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
    fn a_node_that_closes_the_bulk_channel_is_not_a_dead_node() {
        // Cuprated logs `Interface error (Hyper(hyper::Error(ChannelClosed)))`
        // when the client drops a `get_blocks.bin` response it gave up on.
        // That is the bulk path being slow, not the node being gone: the
        // scan has to fall back to per-block JSON instead of backing off.
        assert!(bulk_gave_up(
            "Interface error (Hyper(hyper::Error(ChannelClosed, \"channel closed\")))"
        ));
        assert!(bulk_gave_up("bulk download timed out"));
        assert!(bulk_gave_up("blocks 1-250: connection reset by peer"));
        // A refusal that says what is wrong is not a reason to abandon it.
        assert!(!bulk_gave_up("wallet is not open"));
        assert!(!bulk_gave_up("blocks 1-250: hash mismatch at 17"));
    }

    #[test]
    fn mnemonic_bad_checksum_rejected() {
        // Fixed words rather than a shuffled random seed. Monero's checksum
        // names one of the first 24 words by position, so reordering them
        // only fails when the required word differs from the one stored at
        // the end — with replacements in the draw, a random seed reordered
        // this way is sometimes simply a different valid seed. "abbey" is
        // in the English list and not in this vector, so no data word can
        // ever be the required one.
        let mut words: Vec<&str> = VECTOR_WORDS.split_whitespace().collect();
        assert_eq!(words.len(), 25);
        assert!(!words[..24].contains(&"abbey"));
        words[24] = "abbey";
        assert!(Keys::from_seed_words(&words.join(" ")).is_err());
    }

    /// A block with a non-miner transaction must scan. Regression: the
    /// hash list was moved out of the block before `Scanner::scan`, which
    /// refuses a block whose hash count disagrees with its transactions
    /// ("more/less transactions than it should have"); only coinbase-only
    /// blocks survived that. A v1 non-miner transaction is the cheapest
    /// real repro: the scanner skips v1 payloads wholesale, so nothing
    /// else about the transaction matters.
    #[test]
    fn a_block_with_a_non_miner_transaction_scans() {
        use monero_oxide::{
            block::{Block, BlockHeader},
            transaction::{NotPruned, Timelock},
        };
        let prefix = |inputs| TransactionPrefix {
            additional_timelock: Timelock::None,
            inputs,
            outputs: vec![],
            extra: vec![],
        };
        let miner_tx = Transaction::<NotPruned>::V1 {
            prefix: prefix(vec![Input::Gen(3_824_468)]),
            signatures: vec![],
        };
        let other_tx = Transaction::<NotPruned>::V1 {
            prefix: prefix(vec![]),
            signatures: vec![],
        };
        let other_hash = other_tx.hash();
        let block = Block::new(
            BlockHeader {
                hardfork_version: 16,
                hardfork_signal: 0,
                timestamp: 1_700_000_000,
                previous: [0; 32],
                nonce: 0,
            },
            miner_tx,
            vec![other_hash],
        )
        .expect("coinbase input names the block");
        let scannable = ScannableBlock {
            block,
            transactions: vec![Transaction::from(other_tx)],
            output_index_for_first_ringct_output: Some(0),
        };
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            3_824_468,
        );
        assert_eq!(scan_block(&mut w, scannable, 3_824_468), Ok((0, 0)));
    }

    /// Rows written before fees were kept carry the fee inside `amount`.
    /// Once the chain says what the fee was, the repair subtracts it and
    /// leaves rows that are already right — or not mined yet — alone.
    #[test]
    fn old_outgoing_amounts_lose_their_fee_once_it_is_known() {
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            1_000,
        );
        let row = |kind, height, amount, tx_hash, fee| HistoryEntry {
            kind,
            height,
            amount,
            tx_hash,
            label: String::new(),
            subaddress: None,
            time: 0,
            fee,
            hex: None,
            note: None,
        };
        w.history
            .push(row(EntryKind::Out, 1_001, 1_000, [1; 32], None));
        w.history
            .push(row(EntryKind::Out, 1_002, 2_000, [2; 32], Some(5)));
        w.history
            .push(row(EntryKind::In, 1_003, 3_000, [3; 32], None));
        // A pending send has no block yet, so no fee to fetch.
        w.history.push(row(EntryKind::Out, 0, 4_000, [4; 32], None));

        assert_eq!(w.outgoing_needing_fee(8), vec![[1; 32]]);
        assert_eq!(w.apply_fees(&[([1; 32], 40)]), 1);
        assert_eq!(w.history[0].amount, 960, "the fee is no longer an amount");
        assert_eq!(w.history[0].fee, Some(40));
        assert_eq!(w.history[1].amount, 2_000, "already corrected");
        assert_eq!(w.history[2].amount, 3_000, "incoming untouched");
        assert_eq!(w.history[3].amount, 4_000, "pending untouched");
        assert_eq!(w.apply_fees(&[([1; 32], 40)]), 0, "repair is idempotent");
    }

    /// An old row named the transaction that funded the spent output. The
    /// funding output must predate the row's block; a spending transaction's
    /// own change does not, so a correct row is never mistaken for one.
    #[test]
    fn an_older_funding_transaction_marks_a_legacy_outgoing_row() {
        let funded = [([1; 32], 100), ([2; 32], 150)];
        assert!(funded_before(funded.into_iter(), [1; 32], 160));
        assert!(
            !funded_before(funded.into_iter(), [1; 32], 100),
            "the funding block is not earlier"
        );
        assert!(
            !funded_before(funded.into_iter(), [9; 32], 160),
            "not one of our outputs"
        );
    }

    /// Once two old per-input rows are rewritten to the same spending
    /// transaction, they are one payment and must not be shown twice.
    #[test]
    fn duplicate_outgoing_rows_for_one_spend_collapse() {
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            1_000,
        );
        let row = |kind, height, amount, tx_hash| HistoryEntry {
            kind,
            height,
            amount,
            tx_hash,
            label: "spent".to_string(),
            subaddress: None,
            time: 0,
            fee: Some(5),
            hex: None,
            note: None,
        };
        w.history.push(row(EntryKind::Out, 1_001, 900, [7; 32]));
        w.history.push(row(EntryKind::Out, 1_001, 900, [7; 32]));
        w.history.push(row(EntryKind::In, 1_001, 900, [8; 32]));
        assert_eq!(w.dedupe_outgoing(), 1);
        assert_eq!(w.history.len(), 2);
        assert!(matches!(w.history[1].kind, EntryKind::In), "incoming kept");
        assert_eq!(w.dedupe_outgoing(), 0, "idempotent");
    }

    /// A transaction gets a day to reappear before it is called dropped;
    /// rows from before broadcast times were kept are old enough already.
    #[test]
    fn a_pending_row_matures_before_it_can_be_dropped() {
        let now = 1_700_000_000;
        assert!(pending_is_ripe(0, now), "no broadcast time is old");
        assert!(!pending_is_ripe(now - 60, now), "a minute is not a day");
        assert!(
            pending_is_ripe(now - PENDING_GRACE, now),
            "the grace period is enough"
        );
        assert!(!pending_is_ripe(now + 60, now), "a clock skew is not age");
    }

    /// Deleting a pending send is only safe while nobody has taken its
    /// coins: an input spent in a block (1) or in a pool (2) means the
    /// money left, so the row has to stay.
    #[test]
    fn a_send_is_only_dropped_while_its_coins_are_unspent() {
        let images = [[1; 32], [2; 32]];
        assert_eq!(
            dropped_images(&images, &[0, 0]),
            Some(images.to_vec()),
            "nothing spent: nothing paid"
        );
        assert_eq!(dropped_images(&images, &[0, 1]), None, "mined spend");
        assert_eq!(dropped_images(&images, &[2, 0]), None, "pool spend");
        assert_eq!(dropped_images(&images, &[9]), None, "unknown status");
    }

    /// A pending row is either completed with the chain's height or
    /// removed; an incoming row with the same hash is never touched.
    #[test]
    fn settlement_confirms_or_removes_only_the_pending_send() {
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            1_000,
        );
        let row = |kind, height, tx_hash| HistoryEntry {
            kind,
            height,
            amount: 900,
            tx_hash,
            label: "spent".to_string(),
            subaddress: None,
            time: 1_700_000_000,
            fee: Some(5),
            hex: None,
            note: None,
        };
        w.history.push(row(EntryKind::Out, 0, [1; 32]));
        w.history.push(row(EntryKind::Out, 0, [2; 32]));
        w.history.push(row(EntryKind::In, 1_000, [1; 32]));

        assert_eq!(
            w.settle_pending(&[([1; 32], PendingOutcome::Mined(1_234))]),
            1
        );
        assert_eq!(w.history[0].height, 1_234);
        assert_eq!(w.history[0].time, 0, "the block must date it");
        assert_eq!(w.history[2].height, 1_000, "incoming untouched");

        assert_eq!(
            w.settle_pending(&[([2; 32], PendingOutcome::Dropped { unlock: vec![] })]),
            1
        );
        assert!(!w
            .history
            .iter()
            .any(|h| h.kind == EntryKind::Out && h.tx_hash == [2; 32]));
        assert_eq!(w.history.len(), 2, "the confirmed and incoming rows stay");
    }
