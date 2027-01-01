use super::*;
use monero_address::Network;
use rmcp::model::ContentBlock;
use std::path::PathBuf;
use xmrtui_core::wallet::{EntryKind, HistoryEntry, Keys, OpenWallet};

static UNIQUE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The wallet2 vector the core suite restores from: a real seed, so
/// derived addresses are real addresses, on stagenet only.
const VECTOR_WORDS: &str = "washing thirsty occur lectures tuesday fainted toxic adapt \
        abnormal memoir nylon mostly building shrugged online ember northern \
        ruby woes dauntless boil family illness inroads northern";

fn entry(
    kind: EntryKind,
    height: u64,
    amount: u64,
    hash: u8,
    subaddress: Option<(u32, u32)>,
    time: u64,
    fee: Option<u64>,
) -> HistoryEntry {
    HistoryEntry {
        kind,
        height,
        amount,
        tx_hash: [hash; 32],
        label: format!("row {hash}"),
        subaddress,
        time,
        fee,
        hex: None,
        note: (hash == 3).then(|| "for the rent".to_string()),
    }
}

/// An agent pointed at a wallet whose daemon died after connecting:
/// the seed wallet saved to a temp file, three history rows (one
/// pending send, one receipt on a chain-used subaddress, one dated
/// send) and a label, behind a session whose daemon handle points
/// at a port nothing listens on any more. `sync` therefore fails
/// fast and the tools must still answer from what the file knows.
async fn agent() -> (XmrForAgents, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "xmrtui-mcp-{}-{}",
        std::process::id(),
        UNIQUE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut w = OpenWallet::new(
        Keys::from_seed_words(VECTOR_WORDS).unwrap(),
        Network::Stagenet,
        1_000_000,
    );
    w.file = dir.join("agent.xmrw");
    w.password = zeroize::Zeroizing::new("pw".to_string());
    w.history
        .push(entry(EntryKind::Out, 0, 100, 1, None, 0, Some(7)));
    w.history.push(entry(
        EntryKind::In,
        1_000_002,
        200,
        2,
        Some((0, 3)),
        100,
        None,
    ));
    w.history
        .push(entry(EntryKind::Out, 1_000_003, 300, 3, None, 200, Some(9)));
    // The dated send above is one this wallet built, so it has a tx key.
    w.tx_keys.insert([3; 32], [0x22; 32]);
    w.set_label(Some((0, 3)), "rent").unwrap();
    wallet::save(&w).unwrap();

    // `Session::open` refuses a daemon that will not connect, so
    // serve its one batch probe a parse-error reply (which the
    // transport records as "batches unsupported" and carries on),
    // then drop every later connection on the floor: the handle is
    // real, and every later request fails inside milliseconds.
    let url = fake_daemon_once().await;
    let daemon = Session::connect(&url).await.unwrap();
    // The in-memory wallet is the session's: a history row's
    // subaddress tag is rebuilt from its outputs on open, and these
    // fixture rows carry none, so opening the file would drop 0/3.
    let lanes = xmrtui_core::wallet::FetchLanes::connect(&url, daemon.clone(), 0).await;
    let session = Session {
        wallet: w,
        daemon,
        lanes,
        network: Network::Stagenet,
        daemon_url: url,
        tip: 0,
    };
    let server = XmrForAgents {
        state: Arc::new(Mutex::new(State {
            session: Ok(session),
            reads: true,
            caps: Ok(wallet::SpendCaps::default()),
            allowlist: Ok(None),
            cooldown_secs: Ok(None),
            last_send_unix: None,
            audit_log: None,
            // Deterministic and keyless, so the ghost refusals below
            // are testable whatever the developer's environment holds.
            swaps: SwapRouter::new(
                swap::CypherGoat::from_env(),
                swap::GhostSwap::new(String::new(), String::new()),
            ),
        })),
    };
    (server, dir)
}

/// A loopback HTTP fixture: answer the first request (the connect
/// probe) with a JSON-RPC parse error, then hang up on everything
/// after. Fresh port per call, so the two tool tests never share a
/// wallet lock or a listener.
async fn fake_daemon_once() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut served_probe = false;
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            if served_probe {
                let _ = sock.shutdown().await;
                continue;
            }
            served_probe = true;
            let mut buf = [0u8; 8192];
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(2), sock.read(&mut buf)).await;
            let body =
                r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32700,"message":"Parse error"}}"#;
            let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            let _ = sock.write_all(reply.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });
    url
}

fn text(r: &CallToolResult) -> String {
    match &r.content[0] {
        ContentBlock::Text(t) => t.text.clone(),
        other => panic!("expected text content, got {other:?}"),
    }
}

#[tokio::test]
async fn the_read_tools_answer_without_a_daemon() {
    let (server, dir) = agent().await;

    // get_address: straight from the keys, no daemon round-trip.
    let r = server.get_address(Parameters(NoParams {})).await.unwrap();
    assert!(!r.is_error.unwrap_or(false));
    let v: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
    let main = v["address"].as_str().expect("address");
    assert_eq!(main.len(), 95, "address: {v}");
    assert!(main.starts_with('5'), "stagenet main address: {main}");
    assert_eq!(v["network"], "Stagenet");

    // list_addresses: main plus 0/1..0/3 (0/3 is used on chain), the
    // label attached, and a sync_error instead of silence.
    let r = server
        .list_addresses(Parameters(NoParams {}))
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
    assert_eq!(v["known_subaddresses"], 3);
    assert!(v["sync_error"].is_string(), "got: {v}");
    let rows = v["addresses"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["label"], "main");
    assert_eq!(rows[3]["label"], "sub 3 rent");
    assert_eq!(rows[3]["name"], "rent");
    let sub = rows[1]["address"].as_str().unwrap();
    assert_eq!(sub.len(), 95);
    assert!(sub.starts_with('7'), "stagenet subaddress: {sub}");
    // rows[3] is 0/3: labeled, and its neighbor 0/2 differs.
    assert_ne!(rows[1]["address"], rows[2]["address"]);

    // list_transactions: pending first, then newest.
    let r = server
        .list_transactions(Parameters(ListTransactionsParams {
            limit: None,
            kind: None,
        }))
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
    assert_eq!(v["total"], 3);
    let txs = v["transactions"].as_array().unwrap();
    assert_eq!(txs[0]["pending"], true);
    assert_eq!(txs[0]["direction"], "out");
    assert_eq!(txs[1]["tx_hash"], hex::encode([3; 32]));
    assert_eq!(txs[1]["note"], "for the rent");
    assert_eq!(txs[1]["fee_xmr"], "0.000000000009");
    assert_eq!(txs[2]["subaddress"], "sub 3 rent");
    assert!(txs[2]["fee_xmr"].is_null());

    // kind narrows, limit caps.
    let r = server
        .list_transactions(Parameters(ListTransactionsParams {
            limit: Some(1),
            kind: Some("in".to_string()),
        }))
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
    assert_eq!(v["total"], 1);
    assert_eq!(v["returned"], 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_new_subaddress_moves_the_cursor_and_saves() {
    let (server, dir) = agent().await;

    let r = server
        .new_subaddress(Parameters(NoParams {}))
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
    // 0/3 is used on chain, so the next fresh index is 0/4.
    assert_eq!(v["minor"], 4, "new_subaddress: {v}");
    assert_eq!(v["account"], 0);
    assert_eq!(v["widened"], false);
    assert!(v["rescanned_from"].is_null());
    assert_eq!(v["address"].as_str().unwrap().len(), 95);

    let second = server
        .new_subaddress(Parameters(NoParams {}))
        .await
        .unwrap();
    let v2: serde_json::Value = serde_json::from_str(&text(&second)).unwrap();
    assert_eq!(v2["minor"], 5);
    assert_ne!(v["address"], v2["address"]);

    // The cursor is on disk, not just in memory.
    let reopened = wallet::open(&dir.join("agent.xmrw"), "pw", None).unwrap();
    assert_eq!(reopened.issued_subaddresses(), 5);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn key_export_and_proof_tools_answer_from_the_wallet() {
    let (server, dir) = agent().await;

    // get_keys: same address as get_address, plus both private keys.
    let r = server.get_keys(Parameters(NoParams {})).await.unwrap();
    assert!(!r.is_error.unwrap_or(false), "{}", text(&r));
    let keys: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
    assert_eq!(keys["network"], "Stagenet");
    assert_eq!(keys["address"].as_str().unwrap().len(), 95);
    assert_eq!(keys["view_key"].as_str().unwrap().len(), 64);
    assert_eq!(keys["spend_key"].as_str().unwrap().len(), 64);
    assert_eq!(keys["view_only"], false);
    assert!(keys["warning"].as_str().unwrap().contains("private keys"));
    let addr = server.get_address(Parameters(NoParams {})).await.unwrap();
    let addr: serde_json::Value = serde_json::from_str(&text(&addr)).unwrap();
    assert_eq!(keys["address"], addr["address"]);

    // get_tx_key: the send the fixture built has one; an incoming row
    // and an unknown hash do not.
    let r = server
        .get_tx_key(Parameters(TxKeyParams {
            txid: hex::encode([3; 32]),
        }))
        .await
        .unwrap();
    assert!(!r.is_error.unwrap_or(false), "{}", text(&r));
    let proof: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
    assert_eq!(proof["tx_hash"], hex::encode([3; 32]));
    assert_eq!(proof["tx_key"], "22".repeat(32));
    assert_eq!(proof["transaction"]["direction"], "out");
    assert_eq!(proof["transaction"]["amount_xmr"], "0.0000000003");

    let r = server
        .get_tx_key(Parameters(TxKeyParams {
            txid: hex::encode([2; 32]),
        }))
        .await
        .unwrap();
    assert!(r.is_error.unwrap_or(false));
    assert!(text(&r).contains("no tx key"), "{}", text(&r));

    let r = server
        .get_tx_key(Parameters(TxKeyParams {
            txid: "not-hex".to_string(),
        }))
        .await
        .unwrap();
    assert!(r.is_error.unwrap_or(false));
    assert!(text(&r).contains("32 bytes of hex"), "{}", text(&r));

    // check_tx_key validates caller input before touching the daemon.
    // A canonical scalar: one followed by zeros.
    const TX: [u8; 32] = [3; 32];
    const TX_KEY: &str = "0100000000000000000000000000000000000000000000000000000000000000";
    let bad_tx = server
        .check_tx_key(Parameters(CheckTxKeyParams {
            txid: "zz".to_string(),
            tx_key: TX_KEY.to_string(),
            address: "not-an-address".to_string(),
        }))
        .await
        .unwrap();
    assert!(bad_tx.is_error.unwrap_or(false));
    assert!(
        text(&bad_tx).contains("transaction id"),
        "{}",
        text(&bad_tx)
    );

    let bad_key = server
        .check_tx_key(Parameters(CheckTxKeyParams {
            txid: hex::encode(TX),
            tx_key: "zz".to_string(),
            address: "not-an-address".to_string(),
        }))
        .await
        .unwrap();
    assert!(bad_key.is_error.unwrap_or(false));
    assert!(text(&bad_key).contains("tx key"), "{}", text(&bad_key));

    let bad_addr = server
        .check_tx_key(Parameters(CheckTxKeyParams {
            txid: hex::encode(TX),
            tx_key: TX_KEY.to_string(),
            address: "not-an-address".to_string(),
        }))
        .await
        .unwrap();
    assert!(bad_addr.is_error.unwrap_or(false));
    assert!(text(&bad_addr).contains("address"), "{}", text(&bad_addr));

    // Valid-shaped input gets past parsing and dies at the dead
    // daemon's transaction lookup, proving the proof path ran.
    let gone = server
        .check_tx_key(Parameters(CheckTxKeyParams {
            txid: hex::encode(TX),
            tx_key: TX_KEY.to_string(),
            address: keys["address"].as_str().unwrap().to_string(),
        }))
        .await
        .unwrap();
    assert!(gone.is_error.unwrap_or(false));
    assert!(text(&gone).contains("transaction"), "{}", text(&gone));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn get_keys_reports_a_watch_only_wallet() {
    let (server, dir) = agent().await;
    {
        let mut st = server.state.lock().await;
        let s = st.session.as_mut().unwrap();
        let view_only = Keys::from_view_only_hex(&s.wallet.keys.view_hex()).unwrap();
        s.wallet.keys = view_only;
    }
    let r = server.get_keys(Parameters(NoParams {})).await.unwrap();
    assert!(!r.is_error.unwrap_or(false), "{}", text(&r));
    let keys: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
    assert_eq!(keys["view_only"], true);
    assert!(keys["spend_key"].is_null(), "{keys}");
    assert!(keys["warning"].as_str().unwrap().contains("watch-only"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn wallet_reads_refuse_until_the_owner_opts_in() {
    let (mut server, dir) = agent().await;
    // The fixture defaults to reads on (as `new()` would with
    // XMRTUI_MCP_READS=1); turn them off and every wallet read
    // must refuse before touching the session.
    server.state.lock().await.reads = false;

    let r = server.get_address(Parameters(NoParams {})).await.unwrap();
    assert!(r.is_error.unwrap_or(false));
    assert!(text(&r).contains("XMRTUI_MCP_READS"), "{}", text(&r));

    let r = server.get_balance(Parameters(NoParams {})).await.unwrap();
    assert!(r.is_error.unwrap_or(false));
    assert!(text(&r).contains("XMRTUI_MCP_READS"), "{}", text(&r));

    let r = server
        .list_transactions(Parameters(ListTransactionsParams {
            limit: None,
            kind: None,
        }))
        .await
        .unwrap();
    assert!(r.is_error.unwrap_or(false));
    assert!(text(&r).contains("XMRTUI_MCP_READS"), "{}", text(&r));

    let r = server.get_keys(Parameters(NoParams {})).await.unwrap();
    assert!(r.is_error.unwrap_or(false));
    assert!(text(&r).contains("XMRTUI_MCP_READS"), "{}", text(&r));

    let r = server
        .get_tx_key(Parameters(TxKeyParams {
            txid: hex::encode([3; 32]),
        }))
        .await
        .unwrap();
    assert!(r.is_error.unwrap_or(false));
    assert!(text(&r).contains("XMRTUI_MCP_READS"), "{}", text(&r));

    let r = server
        .check_tx_key(Parameters(CheckTxKeyParams {
            txid: hex::encode([3; 32]),
            tx_key: "22".repeat(32),
            address: "not-an-address".to_string(),
        }))
        .await
        .unwrap();
    assert!(r.is_error.unwrap_or(false));
    assert!(text(&r).contains("XMRTUI_MCP_READS"), "{}", text(&r));

    // The pure gate itself.
    assert!(reads_refusal(false).is_some());
    assert!(reads_refusal(true).is_none());

    let _ = std::fs::remove_dir_all(&dir);
    let _ = &mut server;
}

#[test]
fn bad_kind_and_limits_are_refused_or_capped() {
    assert!(parse_kind(&Some("sideways".to_string())).is_err());
    assert_eq!(
        parse_kind(&Some(" IN ".to_string())).unwrap(),
        Some(EntryKind::In)
    );
    assert_eq!(parse_kind(&None).unwrap(), None);
    assert_eq!(clamp_limit(None), 50);
    assert_eq!(clamp_limit(Some(0)), 1);
    assert_eq!(clamp_limit(Some(99_999)), 500);
}

/// Point the fixture server at a cap set, the way startup would
/// from the environment.
async fn with_caps(server: &XmrForAgents, caps: wallet::SpendCaps) {
    server.state.lock().await.caps = Ok(caps);
}

async fn try_send(server: &XmrForAgents, amount: &str) -> String {
    let valid_stagenet_dest = {
        let st = server.state.lock().await;
        st.session
            .as_ref()
            .unwrap()
            .wallet
            .address_for(Some((0, 1)))
            .unwrap()
    };
    let r = server
        .send(Parameters(SendParams {
            address: valid_stagenet_dest,
            amount: amount.to_string(),
            from: None,
        }))
        .await
        .unwrap();
    assert!(r.is_error.unwrap_or(false), "expected refusal, got {r:?}");
    text(&r)
}

#[tokio::test]
async fn spend_caps_refuse_before_any_sync() {
    let (server, dir) = agent().await;

    // A malformed source is caller-controlled and refused before the
    // state lock or any sync, like a bad amount.
    let bad = server
        .send(Parameters(SendParams {
            address: "somewhere".to_string(),
            amount: "1".to_string(),
            from: Some("nope".to_string()),
        }))
        .await
        .unwrap();
    assert!(bad.is_error.unwrap_or(false), "{bad:?}");
    assert!(text(&bad).contains("bad from"), "{}", text(&bad));

    // The caps are advertised the way an agent reads them.
    let shown = caps_json(&Ok(wallet::SpendCaps {
        per_send: Some(wallet::PICO),
        daily: None,
    }));
    assert_eq!(shown["max_send_xmr"], "1");
    assert!(shown["daily_cap_xmr"].is_null());

    // A cap of zero refuses even dust, naming the variable, and
    // never reaches the dead daemon.
    with_caps(
        &server,
        wallet::SpendCaps {
            per_send: Some(0),
            daily: None,
        },
    )
    .await;
    let msg = try_send(&server, "0.000000000001").await;
    assert!(msg.contains("XMRTUI_MAX_SEND"), "{msg}");

    // Over the per-send cap, refused; at the cap, it gets past
    // the caps and dies at the sync instead (the fake daemon
    // hangs up) — proving the cap, not the wallet, said no above.
    with_caps(
        &server,
        wallet::SpendCaps {
            per_send: Some(wallet::PICO),
            daily: None,
        },
    )
    .await;
    let msg = try_send(&server, "1.5").await;
    assert!(msg.contains("XMRTUI_MAX_SEND"), "{msg}");
    let msg = try_send(&server, "1").await;
    assert!(msg.contains("sync before send failed"), "{msg}");

    // A misconfigured cap refuses every spend loudly rather than
    // silently uncapping.
    server.state.lock().await.caps = Err("XMRTUI_MAX_SEND: bad amount".to_string());
    let msg = try_send(&server, "0.1").await;
    assert!(msg.contains("spend caps misconfigured"), "{msg}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_daily_cap_counts_only_broadcast_sends() {
    let (server, dir) = agent().await;
    // 150 pico sent just now (a broadcast still in history); the
    // fixture's older rows sit outside the window.
    {
        let mut st = server.state.lock().await;
        let s = st.session.as_mut().unwrap();
        s.wallet.history.push(entry(
            EntryKind::Out,
            0,
            150,
            9,
            None,
            wallet::now_unix(),
            Some(1),
        ));
    }
    with_caps(
        &server,
        wallet::SpendCaps {
            per_send: None,
            daily: Some(200),
        },
    )
    .await;

    // 150 + 100 > 200: refused by the daily cap.
    let msg = try_send(&server, "0.0000000001").await;
    assert!(msg.contains("XMRTUI_DAILY_CAP"), "{msg}");
    // 150 + 1 fee + 49 = 200 exactly: allowed past the caps (then the
    // dead daemon's sync stops it). The refusal above added no
    // history row, so it consumed none of the allowance.
    let msg = try_send(&server, "0.000000000049").await;
    assert!(msg.contains("sync before send failed"), "{msg}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// The ghost rail refuses before any network work: an unknown rail
/// names itself, a provider pin on the single-counterparty rail is
/// refused, and a keyless client names the two environment
/// variables — all as tool-level errors an agent can read.
#[tokio::test]
async fn ghost_swap_refusals_happen_before_the_network() {
    let (server, dir) = agent().await;

    let bad = server
        .quote_swap(Parameters(QuoteParams {
            from: "xmr".to_string(),
            to: Some("btc".to_string()),
            amount: 0.1,
            rail: Some("bogus".to_string()),
        }))
        .await
        .unwrap();
    assert!(bad.is_error.unwrap_or(false));
    assert!(text(&bad).contains("bogus"), "{}", text(&bad));

    let no_key = server
        .quote_swap(Parameters(QuoteParams {
            from: "xmr".to_string(),
            to: Some("btc".to_string()),
            amount: 0.1,
            rail: Some("ghostswap".to_string()),
        }))
        .await
        .unwrap();
    assert!(no_key.is_error.unwrap_or(false));
    assert!(
        text(&no_key).contains("GHOSTSWAP_PUBLIC_KEY"),
        "{}",
        text(&no_key)
    );

    let pinned = server
        .create_swap(Parameters(CreateSwapParams {
            from: "xmr".to_string(),
            to: Some("btc".to_string()),
            amount: 0.1,
            rail: Some("ghost".to_string()),
            payout_address: None,
            provider: Some("ChangeNow".to_string()),
        }))
        .await
        .unwrap();
    assert!(pinned.is_error.unwrap_or(false));
    assert!(text(&pinned).contains("provider"), "{}", text(&pinned));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn validate_address_checks_checksum_kind_and_network() {
    let (server, dir) = agent().await;
    // Works even when wallet reads are disabled.
    server.state.lock().await.reads = false;

    let main_addr = {
        let st = server.state.lock().await;
        st.session.as_ref().unwrap().address()
    };

    // Valid stagenet standard address (matches loaded wallet's network).
    let ok = server
        .validate_address(Parameters(ValidateAddressParams {
            address: main_addr.clone(),
            network: None,
        }))
        .await
        .unwrap();
    assert!(!ok.is_error.unwrap_or(false));
    let v: serde_json::Value = serde_json::from_str(&text(&ok)).unwrap();
    assert_eq!(v["valid"], true);
    assert_eq!(v["network"], "Stagenet");
    assert_eq!(v["kind"], "standard");
    assert_eq!(v["network_matches"], true);

    // Explicit wrong network reports network_matches: false.
    let mismatch = server
        .validate_address(Parameters(ValidateAddressParams {
            address: main_addr,
            network: Some("mainnet".to_string()),
        }))
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text(&mismatch)).unwrap();
    assert_eq!(v["valid"], true);
    assert_eq!(v["network_matches"], false);

    // Garbage address returns valid: false.
    let bad = server
        .validate_address(Parameters(ValidateAddressParams {
            address: "not-a-monero-address".to_string(),
            network: None,
        }))
        .await
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text(&bad)).unwrap();
    assert_eq!(v["valid"], false);
    assert!(v["error"].is_string());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn allowlist_cooldown_and_audit_log_guard_sends() {
    let (server, dir) = agent().await;
    let main_addr = {
        let st = server.state.lock().await;
        st.session.as_ref().unwrap().address()
    };

    // Parsing: empty -> None, invalid -> Err, file + inline merge.
    assert_eq!(parse_allowlist(None, None).unwrap(), None);
    assert!(parse_allowlist(Some("bogus"), None).is_err());
    let list_file = dir.join("allowlist.txt");
    std::fs::write(&list_file, format!("# comment\n{main_addr}\n")).unwrap();
    let parsed = parse_allowlist(None, list_file.to_str()).unwrap().unwrap();
    assert!(parsed.contains(&main_addr));

    // Wire allowlist + audit log + uncapped spend caps on the server.
    let audit_path = dir.join("audit.jsonl");
    {
        let mut st = server.state.lock().await;
        st.caps = Ok(wallet::SpendCaps {
            per_send: Some(wallet::PICO),
            daily: None,
        });
        st.allowlist = Ok(Some(parsed));
        st.audit_log = Some(audit_path.clone());
    }

    // Non-allowlisted destination is refused before sync and logged.
    let msg = try_send(&server, "0.1").await;
    assert!(msg.contains("XMRTUI_ALLOWLIST"), "{msg}");

    let log = std::fs::read_to_string(&audit_path).unwrap();
    let line: serde_json::Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(line["tool"], "send");
    assert_eq!(line["ok"], false);
    assert!(line["error"].as_str().unwrap().contains("XMRTUI_ALLOWLIST"));

    // Allowlisted destination gets past allowlist, then hits cooldown.
    {
        let mut st = server.state.lock().await;
        st.cooldown_secs = Ok(Some(60));
        st.last_send_unix = Some(wallet::now_unix());
    }
    let r = server
        .send(Parameters(SendParams {
            address: main_addr.clone(),
            amount: "0.1".to_string(),
            from: None,
        }))
        .await
        .unwrap();
    assert!(r.is_error.unwrap_or(false));
    assert!(
        text(&r).contains("XMRTUI_SEND_COOLDOWN_SECS"),
        "{}",
        text(&r)
    );

    // Once cooldown has elapsed, it reaches the dead daemon's sync.
    server.state.lock().await.last_send_unix = Some(wallet::now_unix().saturating_sub(120));
    let r = server
        .send(Parameters(SendParams {
            address: main_addr,
            amount: "0.1".to_string(),
            from: None,
        }))
        .await
        .unwrap();
    assert!(r.is_error.unwrap_or(false));
    assert!(text(&r).contains("sync before send failed"), "{}", text(&r));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn send_validates_destination_address_and_network_up_front() {
    let (server, dir) = agent().await;
    // Configure caps that would normally refuse any send, so we prove
    // invalid destinations are rejected BEFORE policy checks.
    with_caps(
        &server,
        wallet::SpendCaps {
            per_send: Some(0),
            daily: Some(0),
        },
    )
    .await;

    // Syntactically invalid address is rejected immediately.
    let r = server
        .send(Parameters(SendParams {
            address: "not-a-valid-address".to_string(),
            amount: "1".to_string(),
            from: None,
        }))
        .await
        .unwrap();
    assert!(r.is_error.unwrap_or(false));
    assert!(text(&r).contains("bad destination address"), "{}", text(&r));

    // Valid mainnet address is rejected against the stagenet wallet
    // before policy checks run.
    let mainnet_addr = OpenWallet::new(
        Keys::from_seed_words(VECTOR_WORDS).unwrap(),
        Network::Mainnet,
        0,
    )
    .address();
    let r = server
        .send(Parameters(SendParams {
            address: mainnet_addr,
            amount: "1".to_string(),
            from: None,
        }))
        .await
        .unwrap();
    assert!(r.is_error.unwrap_or(false));
    let msg = text(&r);
    assert!(msg.contains("bad destination address"), "{msg}");
    assert!(msg.contains("stagenet"), "{msg}");
    assert!(msg.contains("mainnet"), "{msg}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn audit_log_tightens_permissions_and_fails_closed_on_send() {
    let (server, dir) = agent().await;
    let dest = {
        let st = server.state.lock().await;
        st.session
            .as_ref()
            .unwrap()
            .wallet
            .address_for(Some((0, 1)))
            .unwrap()
    };
    with_caps(
        &server,
        wallet::SpendCaps {
            per_send: Some(wallet::PICO),
            daily: None,
        },
    )
    .await;

    // Pre-existing 0644 audit file is tightened to 0600 on send.
    let audit_path = dir.join("preexisting-audit.jsonl");
    std::fs::write(&audit_path, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&audit_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    server.state.lock().await.audit_log = Some(audit_path.clone());

    let r = server
        .send(Parameters(SendParams {
            address: dest.clone(),
            amount: "0.1".to_string(),
            from: None,
        }))
        .await
        .unwrap();
    assert!(r.is_error.unwrap_or(false));
    // Reached sync (audit log succeeded), not refused by audit log.
    assert!(text(&r).contains("sync before send failed"), "{}", text(&r));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&audit_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "expected 0600, got {mode:o}");
    }

    // Unwritable audit log path (a directory, or nonexistent parent)
    // refuses send before reaching sync or broadcast.
    server.state.lock().await.audit_log = Some(dir.join("missing-dir").join("audit.jsonl"));
    let r = server
        .send(Parameters(SendParams {
            address: dest,
            amount: "0.1".to_string(),
            from: None,
        }))
        .await
        .unwrap();
    assert!(r.is_error.unwrap_or(false));
    let msg = text(&r);
    assert!(msg.contains("XMRTUI_AUDIT_LOG"), "{msg}");
    assert!(!msg.contains("sync before send failed"), "{msg}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spend_ledger_enforces_daily_cap_and_cooldown_concurrently_and_releases_failures() {
    let dir = std::env::temp_dir().join(format!(
        "xmrtui-mcp-ledger-{}-{}",
        std::process::id(),
        UNIQUE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let wallet_path = dir.join("shared.xmrw");

    let now = 1_700_000_000u64;
    let caps = wallet::SpendCaps {
        per_send: None,
        daily: Some(100),
    };

    // Two concurrent contenders racing for 60 pico each against a 100
    // pico daily cap: at most one reservation may succeed.
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let wp = wallet_path.clone();
            let b = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let ledger = SpendLedger::for_wallet(&wp).unwrap();
                b.wait();
                ledger.reserve(caps, None, None, &[], 60, now)
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let successes: Vec<&String> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    let failures: Vec<&String> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    assert_eq!(successes.len(), 1, "results: {results:?}");
    assert_eq!(failures.len(), 1, "results: {results:?}");
    assert!(failures[0].contains("XMRTUI_DAILY_CAP"), "{failures:?}");

    // Lock and ledger files must be created with 0600 permissions on Unix.
    let ledger = SpendLedger::for_wallet(&wallet_path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let lock_mode = std::fs::metadata(&ledger.lock_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let ledger_mode = std::fs::metadata(&ledger.ledger_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(lock_mode, 0o600);
        assert_eq!(ledger_mode, 0o600);
    }

    // Releasing a failed pre-broadcast reservation restores the allowance.
    ledger
        .release(successes[0], now, wallet::SPEND_WINDOW_SECS)
        .unwrap();
    let id_after_release = ledger.reserve(caps, None, None, &[], 80, now).unwrap();

    // Committing records tx_hash + actual fee, and dedupes against wallet
    // history by txid (fee-inclusive: 80 + 15 = 95).
    let tx_hash = [0xab; 32];
    ledger
        .commit(
            &id_after_release,
            tx_hash,
            80,
            15,
            now,
            wallet::SPEND_WINDOW_SECS,
        )
        .unwrap();
    let history = vec![entry(EntryKind::Out, 0, 80, 0xab, None, now, Some(15))];
    // 95 + 6 = 101 > 100 -> refused.
    let err = ledger
        .reserve(caps, None, None, &history, 6, now)
        .unwrap_err();
    assert!(err.contains("XMRTUI_DAILY_CAP"), "{err}");
    // 95 + 5 = 100 -> allowed (proves txid was deduped, not double-counted).
    let id_exact = ledger.reserve(caps, None, None, &history, 5, now).unwrap();
    ledger
        .release(&id_exact, now, wallet::SPEND_WINDOW_SECS)
        .unwrap();

    // Two concurrent contenders racing against cooldown: at most one
    // reservation may pass within the cooldown window.
    let cd_wallet = dir.join("cooldown.xmrw");
    let uncapped = wallet::SpendCaps {
        per_send: Some(wallet::PICO),
        daily: None,
    };
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let wp = cd_wallet.clone();
            let b = Arc::clone(&barrier);
            std::thread::spawn(move || {
                let ledger = SpendLedger::for_wallet(&wp).unwrap();
                b.wait();
                ledger.reserve(uncapped, Some(60), None, &[], 10, now)
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let ok_count = results.iter().filter(|r| r.is_ok()).count();
    let errs: Vec<&String> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    assert_eq!(ok_count, 1, "results: {results:?}");
    assert_eq!(errs.len(), 1, "results: {results:?}");
    assert!(errs[0].contains("XMRTUI_SEND_COOLDOWN_SECS"), "{errs:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn failed_pre_broadcast_send_releases_ledger_reservation() {
    let (server, dir) = agent().await;
    with_caps(
        &server,
        wallet::SpendCaps {
            per_send: None,
            daily: Some(wallet::PICO),
        },
    )
    .await;

    // First send passes the daily cap, reserves 0.8 XMR, then fails at
    // sync before broadcast and must release its reservation.
    let msg = try_send(&server, "0.8").await;
    assert!(msg.contains("sync before send failed"), "{msg}");

    // Second send of 0.8 XMR would exceed 1.0 XMR if the first
    // reservation had leaked; it must still reach sync instead.
    let msg = try_send(&server, "0.8").await;
    assert!(msg.contains("sync before send failed"), "{msg}");

    let _ = std::fs::remove_dir_all(&dir);
}
