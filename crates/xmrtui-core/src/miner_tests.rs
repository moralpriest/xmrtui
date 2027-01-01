use super::*;

// The fixture is a real `get_block_template` answer (height
// 3,195,018), the nonce at 39 zero in both blobs.
const HASHING: &str = "1010f4bae0b4069d648e741d85ca0e7acb4501f051b27e9b107d3cd7a3f03aa7f776089117c81a00000000e0c20372be23d356347091025c5b5e8f2abf83ab618378565cce2b703491523401";
const TEMPLATE: &str = "1010f4bae0b4069d648e741d85ca0e7acb4501f051b27e9b107d3cd7a3f03aa7f776089117c81a0000000002c681c30101ff8a81c3010180e0a596bb11033b7eedf47baf878f3490cb20b696079c34bd017fe59b0d070e74d73ffabc4bb0e05f011decb630f3148d0163b3bd39690dde4078e4cfb69fecf020d6278a27bad10c58023c0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";

fn fixture() -> Template {
    let body = format!(
        r#"{{"id":"0","jsonrpc":"2.0","result":{{
                "status":"OK",
                "blockhashing_blob":"{HASHING}",
                "blocktemplate_blob":"{TEMPLATE}",
                "difficulty":283305047039,
                "difficulty_top64":0,
                "expected_reward":600000000000,
                "height":3195018,
                "next_seed_hash":"",
                "prev_hash":"9d648e741d85ca0e7acb4501f051b27e9b107d3cd7a3f03aa7f776089117c81a",
                "reserved_offset":131,
                "seed_hash":"e2aa0b7b55042cd48b02e395d78fa66a29815ccc1584e38db2d1f0e8485cd44f",
                "seed_height":3194880,
                "untrusted":false,
                "wide_difficulty":"0x41f64bf3ff"
            }}}}"#
    );
    parse_template(&body).expect("fixture parses")
}

#[test]
fn a_template_parses() {
    let t = fixture();
    assert_eq!(t.height, 3_195_018);
    assert_eq!(t.seed_height, 3_194_880);
    assert_eq!(t.reserved_offset, 131);
    assert_eq!(
        t.prev_hash.as_slice(),
        hex::decode("9d648e741d85ca0e7acb4501f051b27e9b107d3cd7a3f03aa7f776089117c81a")
            .expect("fixture prev_hash")
            .as_slice()
    );
    assert_eq!(t.difficulty, 0x0041_f64b_f3ff);
    assert_eq!(t.expected_reward, 600_000_000_000);
    assert_eq!(t.hashing_blob.len(), 76);
    assert_eq!(t.template_blob.len(), 193);
    assert_eq!(t.nonce_offset(), NONCE_OFFSET);
    assert_eq!(nonce_offset(&t.template_blob), NONCE_OFFSET);
    // The nonce slot is zero in both blobs, as the daemon leaves it.
    assert_eq!(&t.hashing_blob[39..43], &[0, 0, 0, 0]);
    assert_eq!(&t.template_blob[39..43], &[0, 0, 0, 0]);
}

#[test]
fn the_nonce_stamps_into_the_template() {
    let t = fixture();
    let blob = t.blob_with_nonce(0x0102_0304);
    assert_eq!(&blob[39..43], &[0x04, 0x03, 0x02, 0x01]);
    // Nothing else moved.
    assert_eq!(&blob[..39], &t.template_blob[..39]);
    assert_eq!(&blob[43..], &t.template_blob[43..]);
}

#[test]
fn the_target_is_two_pow_256_over_the_difficulty() {
    // Difficulty 1: every digest passes.
    assert_eq!(target_for_difficulty(1), [0xff; 32]);
    assert!(meets_target(&[0xff; 32], 1));
    // Difficulty 0 is the degenerate "no target" the daemon never
    // sends; every digest passes rather than none.
    assert!(meets_target(&[0xff; 32], 0));
    // Difficulty 2: top bit clear passes, set fails.
    let t2 = target_for_difficulty(2);
    let mut half = [0u8; 32];
    half[31] = 0x7f;
    assert!(meets_target(&half, 2));
    let mut over = [0u8; 32];
    over[31] = 0x80;
    assert!(!meets_target(&over, 2));
    let _ = t2;
    // A known pair: 2^256-1 / 283305047039.
    let target = target_for_difficulty(283_305_047_039);
    // The digest equal to the target as LE passes; one above fails.
    assert!(meets_target(&target, 283_305_047_039));
    let mut above = target;
    // Increment the little-endian number.
    let mut i = 0;
    loop {
        let (v, carry) = above[i].overflowing_add(1);
        above[i] = v;
        if !carry || i == 31 {
            break;
        }
        i += 1;
    }
    assert!(!meets_target(&above, 283_305_047_039));
}

/// The search itself, at difficulty 1 where the very first hash is
/// a solution: the worker must report that nonce through the
/// control, and the stamped block must carry it. Cache mode (no
/// dataset) keeps this test fast; the answers are the same.
#[test]
fn the_search_finds_a_nonce_at_difficulty_one() {
    let mut t = fixture();
    t.difficulty = 1;
    t.target = target_for_difficulty(1);
    let control = Arc::new(Control::new());
    let flags = RandomXFlag::get_recommended_flags();
    let cache = RandomXCache::new(flags, &t.seed_hash).expect("cache");
    let vm = RandomXVM::new(flags, Some(cache), None).expect("vm");
    search_with_vm(&t, &control, &vm, 7, 1);
    let found = control.take_found().expect("a solution at difficulty 1");
    assert_eq!(found.nonce, 7);
    let blob = found.template.blob_with_nonce(found.nonce);
    assert_eq!(&blob[39..43], &7u32.to_le_bytes());
    assert!(control.hashes() >= 1);
}

#[test]
fn all_but_two_cores_is_the_default() {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    assert_eq!(default_threads(), cores.saturating_sub(2).max(1));
    assert!(default_threads() >= 1);
}

#[test]
fn the_first_worker_error_wins() {
    let c = Control::new();
    assert!(c.error().is_none());
    c.report_error("randomx vm: boom".to_string());
    c.report_error("randomx hash: later".to_string());
    assert_eq!(c.error().as_deref(), Some("randomx vm: boom"));
}

#[test]
fn seed_heights_and_rewards_follow_consensus() {
    assert_eq!(seed_height_for(3_195_018), 3_194_880);
    assert_eq!(seed_height_for(3_824_911), 3_823_616);
    assert_eq!(seed_height_for(2_112), 0);
    assert_eq!(base_reward(u64::MAX), 600_000_000_000);
    // The pre-tail curve at zero supply is far above the floor.
    assert!(base_reward(0) > 600_000_000_000);
    assert_eq!(decompose(600_000_000_000), vec![600_000_000_000]);
    let chunks = decompose(607_482_080_000);
    assert_eq!(chunks.iter().sum::<u64>(), 607_482_080_000);
    assert!(chunks.iter().all(|c| *c > 0));
}

#[test]
fn the_backlog_fits_inside_the_median_weight() {
    let tx = |hash: u8, fee: u64, weight: u64| BacklogTx {
        hash: [hash; 32],
        fee,
        weight,
    };
    let backlog = vec![tx(1, 100, 60_000), tx(2, 200, 300_000), tx(3, 50, 10_000)];
    let (hashes, fees) = fit_backlog(&backlog, 300_000, 200);
    assert_eq!(hashes.len(), 2);
    assert_eq!(fees, 150);
    assert_eq!(hashes[0], [1; 32]);
    assert_eq!(hashes[1], [3; 32]);
}

#[test]
fn a_locally_built_template_is_a_readable_block() {
    let (keys, _) = crate::wallet::Keys::generate_mnemonic();
    let addr_str = keys.main_address(monero_address::Network::Mainnet);
    let addr = monero_address::MoneroAddress::from_str_with_unchecked_network(&addr_str)
        .expect("test address");
    let spend_pub: EdwardsPoint = addr.spend().into();
    let view_pub: EdwardsPoint = addr.view().into();
    let tx_secret = random_nonzero_scalar();
    let expected_tx_pub = EdwardsPoint::mul_base(&tx_secret).compress().to_bytes();

    let backlog = vec![BacklogTx {
        hash: [7; 32],
        fee: 1_234_000,
        weight: 2_000,
    }];
    let t = assemble_template(
        16,
        3_824_911,
        [9; 32],
        spend_pub,
        view_pub,
        &tx_secret,
        600_000_000_000,
        &backlog,
        300_000,
        724_970_809_702,
        [3; 32],
        1_796_912_000,
    )
    .expect("template assembles");
    assert_eq!(t.height, 3_824_911);
    assert_eq!(t.seed_height, 3_823_616);
    assert_eq!(t.expected_reward, 600_000_000_000);
    assert_eq!(t.hashing_blob.len(), 76);
    let block = Block::read(&mut t.template_blob.as_slice()).expect("block re-reads");
    let prefix = block.miner_transaction().prefix();
    assert_eq!(prefix.inputs, vec![Input::Gen(3_824_911)]);
    assert_eq!(prefix.additional_timelock, Timelock::Block(3_824_911 + 60));
    // HF12+ emits a single coinbase output for the total reward + fees.
    assert_eq!(prefix.outputs.len(), 1);
    assert_eq!(prefix.outputs[0].amount, Some(600_000_000_000 + 1_234_000));
    // Output key must be a derived stealth one-time key, never the raw spend key.
    assert_ne!(
        prefix.outputs[0].key.to_bytes(),
        spend_pub.compress().to_bytes()
    );
    // HF15+ must include the view tag.
    assert!(prefix.outputs[0].view_tag.is_some());
    assert_eq!(prefix.extra.len(), 33);
    assert_eq!(prefix.extra[0], 0x01);
    assert_eq!(&prefix.extra[1..], &expected_tx_pub);
    assert_eq!(block.transactions, vec![[7; 32]]);
    let coinbase_at = t.nonce_offset() + NONCE_LEN;
    let at = coinbase_at + t.reserved_offset as usize;
    assert_eq!(t.template_blob[at], 0x01);
    assert_eq!(&t.template_blob[at + 1..at + 33], &expected_tx_pub);

    // Verify wallet-side cryptographic derivation: D = 8 * a * R,
    // P_0 = H_s(D || varint(0)) * G + B, view_tag = Keccak256("view_tag" || D || varint(0))[0].
    let r_point = curve25519_dalek::edwards::CompressedEdwardsY(expected_tx_pub)
        .decompress()
        .expect("R is a valid ed25519 point");
    let shared = (r_point * *keys.view)
        .mul_by_cofactor()
        .compress()
        .to_bytes();
    let mut hs_in = Vec::new();
    hs_in.extend_from_slice(&shared);
    VarInt::write(&0usize, &mut hs_in).unwrap();
    let hs: DalekScalar = OxideScalar::hash(&hs_in).into();
    let expected_key = (EdwardsPoint::mul_base(&hs) + EdwardsPoint::mul_base(&keys.spend))
        .compress()
        .to_bytes();
    assert_eq!(prefix.outputs[0].key.to_bytes(), expected_key);

    let mut vt_in = b"view_tag".to_vec();
    vt_in.extend_from_slice(&shared);
    VarInt::write(&0usize, &mut vt_in).unwrap();
    let expected_vt = keccak256(&vt_in)[0];
    assert_eq!(prefix.outputs[0].view_tag, Some(expected_vt));

    // End-to-end verification with monero_wallet::Scanner on a coinbase-only block!
    let coinbase_only = assemble_template(
        16,
        3_824_911,
        [9; 32],
        spend_pub,
        view_pub,
        &tx_secret,
        600_000_000_000,
        &[],
        300_000,
        724_970_809_702,
        [3; 32],
        1_796_912_000,
    )
    .expect("coinbase-only template");
    let coinbase_block = Block::read(&mut coinbase_only.template_blob.as_slice()).unwrap();
    let mut scanner = monero_wallet::Scanner::new(keys.view_pair());
    let scanned = scanner
        .scan(monero_daemon_rpc::prelude::ScannableBlock {
            block: coinbase_block,
            transactions: vec![],
            output_index_for_first_ringct_output: Some(0),
        })
        .expect("scanner scans locally built coinbase block")
        .ignore_additional_timelock();
    assert_eq!(
        scanned.len(),
        1,
        "scanner must recognize the coinbase output"
    );
    assert_eq!(scanned[0].commitment().amount, 600_000_000_000);

    // HF12..14: single output, no view tag; pre-HF12: decimal decompose, no view tag.
    let (hf14, _) = coinbase_prefix(
        14,
        2_000_000,
        601_234_000_000,
        spend_pub,
        view_pub,
        &tx_secret,
    );
    assert_eq!(hf14.outputs.len(), 1);
    assert!(hf14.outputs[0].view_tag.is_none());

    let (hf11, _) = coinbase_prefix(
        11,
        1_500_000,
        601_234_000_000,
        spend_pub,
        view_pub,
        &tx_secret,
    );
    assert!(hf11.outputs.len() > 1);
    assert!(hf11.outputs.iter().all(|o| o.view_tag.is_none()));
}

#[test]
fn parse_template_validates_both_blobs_and_stratum_rejects_zero_32b_target() {
    // Short template_blob with valid hashing_blob must be refused.
    let body = format!(
        r#"{{"id":"0","jsonrpc":"2.0","result":{{
                "status":"OK",
                "blockhashing_blob":"{HASHING}",
                "blocktemplate_blob":"1010",
                "difficulty":1,
                "seed_hash":"e2aa0b7b55042cd48b02e395d78fa66a29815ccc1584e38db2d1f0e8485cd44f"
            }}}}"#
    );
    let err = parse_template(&body).unwrap_err();
    assert!(err.contains("template blob too short"), "{err}");

    // All-zero 32-byte Stratum target must be rejected.
    let err = decode_stratum_target(&"00".repeat(32)).unwrap_err();
    assert!(err.contains("zero"), "{err}");
}

#[test]
fn search_with_vm_clamps_zero_stride() {
    let mut t = fixture();
    t.difficulty = 1;
    t.target = target_for_difficulty(1);
    let control = Arc::new(Control::new());
    let flags = RandomXFlag::get_recommended_flags();
    let cache = RandomXCache::new(flags, &t.seed_hash).expect("cache");
    let vm = RandomXVM::new(flags, Some(cache), None).expect("vm");
    search_with_vm(&t, &control, &vm, 0, 0);
    assert!(control.take_found().is_some());
}

#[tokio::test]
async fn stratum_connect_honors_tor_mode_and_never_leaks_clearnet() {
    // Bind then drop a local port so SOCKS is guaranteed closed.
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed.local_addr().unwrap();
    drop(closed);
    let dead_socks = closed_addr.to_string();

    // Mode::Off refuses .onion pools.
    let err = StratumClient::connect_with(
        "pool.onion:3333",
        "4addr",
        crate::tor::Mode::Off,
        &dead_socks,
    )
    .await
    .err()
    .expect("Mode::Off must refuse .onion");
    assert!(err.contains("/set tor on"), "{err}");

    // Mode::Only routes clearnet and lookalike 127.* hosts through SOCKS (never direct).
    let err = StratumClient::connect_with(
        "pool.example.invalid:3333",
        "4addr",
        crate::tor::Mode::Only,
        &dead_socks,
    )
    .await
    .err()
    .expect("Mode::Only must route clearnet through SOCKS");
    assert!(err.contains("tor socks"), "{err}");

    let err = StratumClient::connect_with(
        "127.attacker.com:3333",
        "4addr",
        crate::tor::Mode::Only,
        &dead_socks,
    )
    .await
    .err()
    .expect("Mode::Only must not treat 127.attacker.com as loopback");
    assert!(err.contains("tor socks"), "{err}");
}

#[tokio::test]
async fn stratum_line_limit_and_submit_reply_correlation() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};

    // 1. Oversized line (> 64 KiB) fails cleanly.
    let oversized = vec![b'a'; MAX_STRATUM_LINE + 128];
    let mut cursor = tokio::io::BufReader::new(std::io::Cursor::new(oversized));
    let err = read_line_limited(&mut cursor, MAX_STRATUM_LINE)
        .await
        .unwrap_err();
    assert!(err.contains("exceeded"), "{err}");

    // 2. Submit correlates JSON-RPC id, buffers interleaved job push, and reports rejections.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seed = "e2aa0b7b55042cd48b02e395d78fa66a29815ccc1584e38db2d1f0e8485cd44f";
    let server = tokio::spawn(async move {
        let (sock, _) = listener.accept().await.unwrap();
        let (r, mut w) = sock.into_split();
        let mut r = tokio::io::BufReader::new(r);
        let mut line = String::new();
        // Login
        r.read_line(&mut line).await.unwrap();
        let login_resp = format!(
            r#"{{"id":1,"jsonrpc":"2.0","error":null,"result":{{"id":"sess1","job":{{"job_id":"j1","blob":"{HASHING}","target":"ffffffff","seed_hash":"{seed}","height":10}}}}}}"#
        );
        w.write_all(format!("{login_resp}\n").as_bytes())
            .await
            .unwrap();

        // First submit: push a job first, then accept id=2.
        line.clear();
        r.read_line(&mut line).await.unwrap();
        let job_push = format!(
            r#"{{"jsonrpc":"2.0","method":"job","params":{{"job_id":"j2","blob":"{HASHING}","target":"ffffffff","seed_hash":"{seed}","height":11}}}}"#
        );
        w.write_all(format!("{job_push}\n").as_bytes())
            .await
            .unwrap();
        w.write_all(
            b"{\"id\":2,\"jsonrpc\":\"2.0\",\"error\":null,\"result\":{\"status\":\"OK\"}}\n",
        )
        .await
        .unwrap();

        // Second submit (id=3): reject.
        line.clear();
        r.read_line(&mut line).await.unwrap();
        w.write_all(b"{\"id\":3,\"jsonrpc\":\"2.0\",\"error\":{\"code\":-1,\"message\":\"low diff\"},\"result\":null}\n")
                .await
                .unwrap();
    });

    let (mut client, job1) = StratumClient::connect_with(
        &addr.to_string(),
        "4addr",
        crate::tor::Mode::Only,
        "127.0.0.1:1",
    )
    .await
    .expect("loopback pool allowed in Mode::Only");
    assert_eq!(job1.job_id, "j1");

    let share = StratumShare {
        job_id: "j1".into(),
        nonce_hex: "00000001".into(),
        result_hex: "00".repeat(32),
    };
    client.submit(&share).await.expect("first share accepted");
    // Buffered job push must be returned by poll_job immediately.
    let job2 = client
        .poll_job(Duration::from_millis(50))
        .await
        .unwrap()
        .expect("buffered job returned");
    assert_eq!(job2.job_id, "j2");

    let err = client.submit(&share).await.unwrap_err();
    assert!(err.contains("low diff"), "{err}");
    server.await.unwrap();
}

#[tokio::test]
#[ignore = "needs a live daemon (cuprated) answering get_miner_data"]
async fn a_local_template_builds_and_searches_against_a_live_node() {
    let daemon =
        std::env::var("MINER_TEST_DAEMON").unwrap_or_else(|_| "http://127.0.0.1:18081".to_string());
    let t = build_template_local(
            &daemon,
            "41wEN2fCE4HLhknjL2hKi9VbpMUDEt6WuR3J5u4Q5nkfKTnomJ7yFjtBafP4Xkh1xyTN1KBGgGb5xebGgKWyDkRFFduvzGA",
        )
        .await
        .expect("local template against live node");
    assert!(t.height > 0);
    assert!(t.difficulty > 0);
    let block = Block::read(&mut t.template_blob.as_slice()).expect("block re-reads");
    assert_eq!(block.number(), t.height as usize);
    let control = Arc::new(Control::new());
    let handles = spawn_workers(t, Arc::clone(&control), 2, None);
    std::thread::sleep(Duration::from_secs(3));
    control.stop();
    for h in handles {
        let _ = h.join();
    }
    assert!(control.hashes() > 0, "workers hashed");
    assert!(
        control.error().is_none(),
        "no worker error: {:?}",
        control.error()
    );
}

#[test]
fn a_bad_template_is_refused() {
    let err = parse_template(r#"{"error":{"code":-1,"message":"no"}}"#).unwrap_err();
    assert!(err.contains("get_block_template"), "{err}");
    let err = parse_template(r#"{"result":{"status":"FAIL"}}"#).unwrap_err();
    assert!(err.contains("FAIL"), "{err}");
}
