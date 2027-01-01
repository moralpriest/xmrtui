use super::*;

fn sample_order(id: &str, created_at: u64) -> SavedOrder {
    SavedOrder {
        rail: Rail::CypherGoat,
        rate_mode: RateMode::Floating,
        trade_id: id.to_string(),
        status: TradeStatus::Waiting,
        ticker_from: "btc".to_string(),
        ticker_to: "xmr".to_string(),
        amount_from: 0.1,
        amount_to: 1.5,
        created_at,
    }
}

#[test]
fn rate_mode_round_trip_and_toggle() {
    assert_eq!(RateMode::default(), RateMode::Floating);
    assert_eq!(RateMode::Floating.toggle(), RateMode::Fixed);
    assert_eq!(RateMode::Fixed.toggle(), RateMode::Floating);
    assert_eq!(RateMode::parse("fixed"), RateMode::Fixed);
    assert_eq!(RateMode::parse("floating"), RateMode::Floating);
    assert_eq!(RateMode::parse("unknown"), RateMode::Floating);
    assert_eq!(RateMode::parse_opt(None).unwrap(), RateMode::Floating);
    assert_eq!(RateMode::parse_opt(Some("fixed")).unwrap(), RateMode::Fixed);
    assert!(RateMode::parse_opt(Some("bogus")).is_err());
}

#[test]
fn saved_orders_round_trip_without_addresses() {
    let orders = vec![sample_order("CG-1", 10), sample_order("CG-2", 20)];
    let text = render_orders(&orders);
    assert!(!text.contains("bc1"), "no address belongs in the file");
    let back = parse_orders(&text);
    assert_eq!(back.len(), 2);
    // Newest first.
    assert_eq!(back[0].trade_id, "CG-2");
    assert_eq!(back[1].trade_id, "CG-1");
    assert_eq!(back[0].ticker_from, "btc");
    assert_eq!(back[0].status, TradeStatus::Waiting);
}

#[test]
fn upsert_updates_in_place_and_caps_the_list() {
    let mut orders: Vec<SavedOrder> = Vec::new();
    for i in 0..(MAX_SAVED_ORDERS + 5) {
        upsert_order(&mut orders, sample_order(&format!("CG-{i}"), i as u64));
    }
    assert_eq!(orders.len(), MAX_SAVED_ORDERS);
    assert_eq!(orders[0].trade_id, format!("CG-{}", MAX_SAVED_ORDERS + 4));

    let created = orders
        .iter()
        .find(|o| o.trade_id == "CG-10")
        .unwrap()
        .created_at;
    assert_eq!(created, 10);
    let mut same = sample_order("CG-10", 500);
    same.status = TradeStatus::Finished;
    upsert_order(&mut orders, same);
    let row = orders.iter().find(|o| o.trade_id == "CG-10").unwrap();
    assert_eq!(row.created_at, created, "update keeps the original time");
    assert_eq!(row.status, TradeStatus::Finished);
    assert_eq!(orders.iter().filter(|o| o.trade_id == "CG-10").count(), 1);
}

#[test]
fn not_found_errors_are_recognised() {
    assert!(order_not_found("cyphergoat: Transaction not found"));
    assert!(order_not_found("ghostswap: swap not found (404)"));
    assert!(!order_not_found("cyphergoat: could not reach api"));
    assert!(!order_not_found(""));
}

#[test]
fn bad_rows_are_skipped_not_trusted() {
    let text = "v1\t10\tcyphergoat\tCG-1\twaiting\tbtc\txmr\t0.1\t1.5\n\
                    garbage\n\
                    v1\t10\tsky\tCG-2\twaiting\tbtc\txmr\t0.1\t1.5\n";
    let back = parse_orders(text);
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].trade_id, "CG-1");
}

/// The shape `/estimate` really returns, trimmed to three partners.
const ESTIMATE: &str = r#"{
        "min": 0.01886,
        "rates": {
            "Results": [
                {"Exchange": "Bitania", "Amount": 0.00353161, "KYCScore": 0, "Markup": 0},
                {"Exchange": "StereoSwap", "Amount": 0.00348772, "KYCScore": 1, "Markup": 0},
                {"Exchange": "Exolix", "Amount": 0.00335466, "KYCScore": 0, "Markup": 0},
                {"Exchange": "ChangeNow", "Amount": 0.00330000, "KYCScore": 2, "Markup": 0}
            ],
            "Min": 0,
            "TradeValue_fiat": 209.48,
            "EstimateId": 4699487
        }
    }"#;

/// A created swap: `/swap` wraps the transaction, and the deposit
/// address is the only field the user must act on.
const SWAP: &str = r#"{"transaction": {
        "Coin1": "xmr", "Coin2": "btc", "Network1": "xmr", "Network2": "btc",
        "Address": "bc1qexample", "EstimateAmount": 0.00353161,
        "Provider": "Bitania", "Id": "abc123", "SendAmount": 0.5,
        "Status": "waiting", "KYC": "no", "CGID": "CG-ABC123", "Done": false
    }}"#;

#[test]
fn an_estimate_becomes_a_ranked_run_of_quotes() {
    let v: Value = serde_json::from_str(ESTIMATE).expect("json");
    let mut quotes: Vec<Quote> = v
        .pointer("/rates/Results")
        .and_then(Value::as_array)
        .expect("results")
        .iter()
        .map(|q| Quote {
            provider: str_field(q, "Exchange"),
            amount_to: num(&q["Amount"]),
            kyc_level: num(&q["KYCScore"]).clamp(0.0, 255.0) as u8,
        })
        .collect();
    quotes.sort_by(|a, b| b.amount_to.partial_cmp(&a.amount_to).expect("order"));
    assert_eq!(quotes[0].provider, "Bitania", "best rate first");
    assert_eq!(quotes[0].kyc_level, 0);
    assert_eq!(quotes[0].kyc_label(), "none");
    assert_eq!(quotes[1].kyc_level, 1);
    assert_eq!(quotes[1].kyc_label(), "rare", "not the same as KYC");
    assert_eq!(quotes[3].kyc_label(), "may ask");
    assert!(quotes[0].kyc_note().contains("does not routinely ask"));
    assert_eq!(str_field(&v["rates"], "EstimateId"), "4699487");
}

#[test]
fn a_created_swap_parses_to_a_deposit_instruction() {
    let v: Value = serde_json::from_str(SWAP).expect("json");
    let t = parse_trade(&v);
    assert_eq!(t.trade_id, "CG-ABC123", "tracked by the CGID");
    assert_eq!(t.deposit_addr, "bc1qexample");
    assert_eq!(t.status, TradeStatus::Waiting);
    assert_eq!(t.provider, "Bitania");
    assert_eq!(t.amount_from, 0.5);
    assert_eq!(t.amount_to, 0.00353161);
    assert_eq!(
        (t.ticker_from.as_str(), t.ticker_to.as_str()),
        ("xmr", "btc")
    );
    assert!(!t.status.done());
}

#[test]
fn a_bare_transaction_parses_too() {
    let v: Value = serde_json::from_str(SWAP).expect("json");
    let t = parse_trade(&v["transaction"]);
    assert_eq!(t.trade_id, "CG-ABC123");
    assert_eq!(t.status, TradeStatus::Waiting);
}

#[test]
fn a_done_swap_with_an_unknown_status_is_finished() {
    let mut v: Value = serde_json::from_str(SWAP).expect("json");
    v["transaction"]["Status"] = Value::String("something-new".into());
    v["transaction"]["Done"] = Value::Bool(true);
    assert_eq!(parse_trade(&v).status, TradeStatus::Finished);
}

/// The affiliate only earns when the code reaches CypherGoat, so the
/// request itself is checked against a local listener: it is the one
/// proof that needs no real trade to be placed.
#[tokio::test]
async fn a_created_swap_carries_the_affiliate_code() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut seen = String::new();
        let mut buf = [0u8; 1024];
        while !seen.contains("\r\n\r\n") {
            let n = sock.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            seen.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        let body = r#"{"transaction":{"CGID":"CG-test","Address":"4addr","Status":"waiting"}}"#;
        let res = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        sock.write_all(res.as_bytes()).await.unwrap();
        seen
    });

    // A direct client: the test must not depend on Tor being up.
    let cg = CypherGoat {
        client: Some({
            #[allow(deprecated)]
            let _ = rustls::crypto::ring::default_provider().install_default();
            reqwest::Client::new()
        }),
        base: format!("http://{addr}"),
        api_key: Zeroizing::new("test".to_string()),
        relay: false,
    };
    cg.create(
        "",
        "xmr",
        "btc",
        "xmr",
        "btc",
        1.0,
        "4addr",
        "fixedfloat",
        RateMode::Floating,
    )
    .await
    .unwrap();

    let request = server.await.unwrap();
    let line = request.lines().next().unwrap_or_default();
    assert!(line.starts_with("GET /swap?"), "{line}");
    assert!(line.contains("affiliate=CGE4907244"), "{line}");
    assert!(line.contains("source=xmrtui"), "{line}");
}

/// A refusal used to reach the pane as
/// `cyphergoat: HTTP 400 {"error":{}}` — the body is an unnamed
/// object, so the user learned nothing about which of the four
/// numbers on the form was the problem. The order now rides along
/// in the message, and the useless body does not.
#[tokio::test]
async fn a_refused_swap_names_the_order_it_sent() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 1024];
        let _ = sock.read(&mut buf).await;
        let body = r#"{"error":{}}"#;
        let res = format!(
                "HTTP/1.1 400 Bad Request\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        sock.write_all(res.as_bytes()).await.unwrap();
    });

    let cg = CypherGoat {
        client: Some({
            #[allow(deprecated)]
            let _ = rustls::crypto::ring::default_provider().install_default();
            reqwest::Client::new()
        }),
        base: format!("http://{addr}"),
        api_key: Zeroizing::new("test".to_string()),
        relay: false,
    };
    let err = cg
        .create(
            "",
            "xmr",
            "btc",
            "xmr",
            "btc",
            0.0001,
            "4addr",
            "Bitania",
            RateMode::Floating,
        )
        .await
        .unwrap_err();
    assert_eq!(err, "cyphergoat: HTTP 400 — xmr→btc 0.0001 via Bitania");
    server.await.unwrap();
}

/// A dead host used to reach the pane as `http: error sending request
/// for url (…?amount=0.11&…)`. The message names the host and route
/// now, and keeps the query (amount, payout address) out of the log.
#[tokio::test]
async fn an_unreachable_host_says_which_route_failed() {
    // Bind then drop, so the port is almost certainly closed.
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let cg = CypherGoat {
        client: Some({
            #[allow(deprecated)]
            let _ = rustls::crypto::ring::default_provider().install_default();
            reqwest::Client::new()
        }),
        base: format!("http://{addr}"),
        api_key: Zeroizing::new("test".to_string()),
        relay: false,
    };
    let err = match cg
        .quote("eth", "xmr", "eth", "xmr", 0.11, RateMode::Floating)
        .await
    {
        Ok(r) => panic!(
            "nothing is listening, yet {} rates came back",
            r.quotes.len()
        ),
        Err(e) => e,
    };
    assert!(err.starts_with("cyphergoat: "), "{err}");
    assert!(!err.contains("http: "), "reqwest's own text leaked: {err}");
    assert!(!err.contains("amount"), "the query is not a message: {err}");
    assert!(err.contains(&addr.to_string()), "{err}");
}

/// A connection dropped without an answer is retried exactly once, so
/// a quote survives a proxy restart instead of costing the user a key
/// press. The second attempt is the one that answers here.
#[tokio::test]
async fn a_quote_retries_once_after_a_dropped_connection() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        // First attempt: accept and hang up, like a proxy that died.
        let (first, _) = listener.accept().await.unwrap();
        drop(first);
        // Second attempt: answer normally.
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 1024];
        let _ = sock.read(&mut buf).await;
        let res = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                ESTIMATE.len(),
                ESTIMATE
            );
        sock.write_all(res.as_bytes()).await.unwrap();
    });

    let cg = CypherGoat {
        client: Some({
            #[allow(deprecated)]
            let _ = rustls::crypto::ring::default_provider().install_default();
            reqwest::Client::new()
        }),
        base: format!("http://{addr}"),
        api_key: Zeroizing::new("test".to_string()),
        relay: false,
    };
    let rate = match cg
        .quote("eth", "xmr", "eth", "xmr", 0.11, RateMode::Floating)
        .await
    {
        Ok(r) => r,
        Err(e) => panic!("the retry did not happen: {e}"),
    };
    assert_eq!(rate.provider, "Bitania");
    assert_eq!(rate.min_from, 0.01886, "the pair minimum rides along");
    server.await.unwrap();
}

#[test]
fn a_deposit_qr_names_the_chain_when_it_can() {
    // Native coins carry the amount in their own unit.
    assert_eq!(
        deposit_uri("btc", "bc1qexample", 0.00353161),
        "bitcoin:bc1qexample?amount=0.00353161"
    );
    assert_eq!(
        deposit_uri("xmr", "4addr", 0.5),
        "monero:4addr?tx_amount=0.5"
    );
    // Ethereum's URI counts wei, so the same half coin is not 0.5.
    assert_eq!(
        deposit_uri("eth", "0xabc", 0.5),
        "ethereum:0xabc?value=500000000000000000"
    );
    // A token has no safe transfer URI without its contract and
    // decimals: the address alone is the honest payload.
    assert_eq!(deposit_uri("usdt", "Taddr", 12.5), "Taddr");
    assert_eq!(deposit_uri("usdc", "0xabc", 1.0), "0xabc");
    assert_eq!(deposit_uri("btc", "  ", 1.0), "", "no address, no payload");
}

#[test]
fn a_uri_amount_drops_trailing_zeros() {
    assert_eq!(uri_amount(0.5), "0.5");
    assert_eq!(uri_amount(1.0), "1");
    assert_eq!(uri_amount(0.00000001), "0.00000001");
    assert_eq!(uri_amount(-1.0), "0", "a payout is never negative");
    assert_eq!(uri_amount(f64::NAN), "0");
}

#[test]
fn the_catalogue_collapses_duplicate_rows() {
    let json = r#"[
            {"ticker":"usdt","name":"Tether USD","network":"tron"},
            {"ticker":"usdt","name":"Tether USD","network":"eth"},
            {"ticker":"usdt","name":"Tether USD","network":"tron"},
            {"ticker":"","name":"nameless","network":"eth"},
            {"ticker":"doge","name":"Dogecoin"}
        ]"#;
    let assets = parse_assets(json);
    assert_eq!(assets.len(), 2, "one row per ticker and chain: {assets:?}");
    assert_eq!(assets[0].network, "eth");
    assert_eq!(assets[1].network, "tron");
    // A row with no chain cannot name one, so it is not offered.
    assert!(parse_assets("not json").is_empty());
}

#[test]
fn a_search_finds_an_asset_by_ticker_name_or_chain() {
    let tether = Asset::new("usdt", "Tether USD", "tron");
    assert!(tether.matches("usdt"));
    assert!(tether.matches("tether"));
    assert!(tether.matches("tron"));
    assert!(tether.matches("  "));
    assert!(!tether.matches("sol"));
}

#[test]
fn the_builtin_catalogue_keeps_every_chain_of_a_multi_chain_asset() {
    let assets = builtin_assets();
    assert!(SwapState::multi_net("usdt", &assets), "usdt is on several");
    assert!(!SwapState::multi_net("xmr", &assets), "xmr is on one");
    let tether = assets.iter().filter(|a| a.ticker == "usdt").count();
    assert!(
        tether >= 7,
        "tron, eth, bsc, sol, poly, arb, algo: {tether}"
    );
}

#[test]
fn a_side_falls_back_to_the_tickers_usual_chain() {
    let s = SwapState {
        to: "usdt".to_string(),
        ..Default::default()
    };
    let assets = builtin_assets();
    assert_eq!(
        s.net_of(false, &assets),
        "tron",
        "nothing picked: the classic chain"
    );
    let s = SwapState {
        to: "usdt".to_string(),
        to_net: "eth".to_string(),
        ..Default::default()
    };
    assert_eq!(s.net_of(false, &assets), "eth", "a picked chain wins");
    // A ticker edited after the chain was picked cannot keep it.
    let s = SwapState {
        to: "doge".to_string(),
        to_net: "eth".to_string(),
        ..Default::default()
    };
    assert_eq!(s.net_of(false, &assets), "doge", "doge is not on eth");
}

/// The choice is made from the environment, with `direct` able to
/// override whatever a build compiled in: unset and blank fall back to
/// [`builtin_relay`], and `direct` turns even that off.
#[test]
fn a_relay_is_chosen_by_the_environment_or_the_build() {
    assert_eq!(relay_choice(None), builtin_relay());
    assert_eq!(relay_choice(Some("  ")), builtin_relay(), "blank is unset");
    assert_eq!(
        relay_choice(Some(" https://swap.example.org/ ")),
        Some("https://swap.example.org".to_string()),
        "the trailing slash would double up the route"
    );
    assert_eq!(relay_choice(Some("direct")), None);
    assert_eq!(
        relay_choice(Some("OFF")),
        None,
        "an escape hatch is not case-sensitive"
    );
    assert_eq!(relay_choice(Some("none")), None);
    if RELAY_DEFAULT.trim().is_empty() {
        assert_eq!(builtin_relay(), None, "a checkout talks to the API");
    }
}

#[test]
fn a_relay_client_holds_no_key_and_needs_none() {
    let relay = CypherGoat::via_relay("https://swap.example.org/".to_string());
    assert!(relay.relay);
    assert!(relay.ready(), "a relay needs nothing from this machine");
    assert!(relay.api_key.is_empty());
    assert_eq!(relay.base, "https://swap.example.org");

    let direct = CypherGoat::new(" k ".to_string());
    assert!(!direct.relay);
    assert!(direct.ready());
    assert_eq!(direct.api_key.as_str(), "k");
    assert_eq!(direct.base, API_BASE);
    assert!(!CypherGoat::new(String::new()).ready(), "no key, no swaps");
}

#[test]
fn wei_uses_exact_decimal_scaling_without_float_drift() {
    assert_eq!(wei(0.5), "500000000000000000");
    assert_eq!(wei(0.3), "300000000000000000");
    assert_eq!(wei(1.15), "1150000000000000000");
    assert_eq!(wei(0.000000000000000001), "1");
    assert_eq!(wei(0.0), "0");
    assert_eq!(wei(-1.0), "0");
    assert_eq!(wei(f64::NAN), "0");
}

#[test]
fn cyphergoat_body_error_prefers_message_over_error() {
    // Previously `.max()` compared strings lexicographically, so "bad" beat "amount too low".
    let v: Value = serde_json::from_str(r#"{"error":"bad","message":"amount too low"}"#).unwrap();
    assert_eq!(cyphergoat_body_error(&v).as_deref(), Some("amount too low"));

    let v: Value = serde_json::from_str(r#"{"error":"bad pair"}"#).unwrap();
    assert_eq!(cyphergoat_body_error(&v).as_deref(), Some("bad pair"));

    let v: Value = serde_json::from_str(r#"{"error":{}}"#).unwrap();
    assert_eq!(cyphergoat_body_error(&v).as_deref(), Some("swap refused"));

    let v: Value = serde_json::from_str(r#"{"error":null}"#).unwrap();
    assert_eq!(cyphergoat_body_error(&v), None);
}

#[test]
fn swap_http_client_caches_by_proxy_and_fails_closed() {
    assert!(swap_http_client_for(None).is_ok());
    assert!(swap_http_client_for(Some("socks5h://127.0.0.1:9050".to_string())).is_ok());
    let err = swap_http_client_for(Some("://bad proxy\n".to_string())).unwrap_err();
    assert!(err.contains("tor proxy"), "{err}");
}

#[test]
fn write_orders_creates_0600_atomically() {
    let dir = std::env::temp_dir().join(format!("xmrtui-swaps-mode-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("swaps");
    write_orders(&path, &[sample_order("CG-99", 42)]).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let back = parse_orders(&std::fs::read_to_string(&path).unwrap());
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].trade_id, "CG-99");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn raw_http_error_body_is_truncated_and_stripped_of_controls() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 1024];
        let _ = sock.read(&mut buf).await;
        let body = format!("\x1b[31m<html>\n{}\n</html>", "A".repeat(400));
        let res = format!(
            "HTTP/1.1 502 Bad Gateway\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        sock.write_all(res.as_bytes()).await.unwrap();
    });

    let cg = CypherGoat {
        client: Some(crate::tor::client_builder().build().unwrap()),
        base: format!("http://{addr}"),
        api_key: Zeroizing::new("test".to_string()),
        relay: false,
    };
    let err = cg.status("CG-1").await.unwrap_err();
    assert!(!err.contains('\x1b'), "ANSI escape leaked: {err:?}");
    assert!(!err.contains('\n'), "newline leaked: {err:?}");
    assert!(err.len() < 260, "unbounded error body: {}", err.len());
    server.await.unwrap();
}

#[test]
fn catalogue_uses_cyphergoat_onion_whenever_tor_is_on() {
    assert_eq!(coins_url(crate::tor::Mode::Off), COINS_URL);
    assert_eq!(coins_url(crate::tor::Mode::On), COINS_URL_ONION);
    assert_eq!(coins_url(crate::tor::Mode::Only), COINS_URL_ONION);
    assert!(
        crate::tor::is_onion(COINS_URL_ONION),
        "onion catalogue must be a .onion host: {COINS_URL_ONION}"
    );
    assert!(COINS_URL_ONION.starts_with("http://"));
    assert!(COINS_URL_ONION.ends_with("/static/coins.json"));
}

#[tokio::test]
#[ignore = "needs a live Tor SOCKS proxy"]
async fn live_cyphergoat_onion_catalogue() {
    let proxy = reqwest::Proxy::all(format!("socks5h://{}", crate::tor::socks_addr()))
        .expect("tor socks proxy");
    let client = crate::tor::client_builder()
        .timeout(Duration::from_secs(20))
        .proxy(proxy)
        .build()
        .expect("tor http client");
    let cg = CypherGoat {
        client: Some(client),
        base: API_BASE.to_string(),
        api_key: Zeroizing::new(String::new()),
        relay: false,
    };
    let assets = cg
        .assets_from(COINS_URL_ONION)
        .await
        .expect("onion coins.json");
    assert!(
        assets
            .iter()
            .any(|a| a.ticker == "xmr" && a.network == "xmr"),
        "expected xmr in {} assets",
        assets.len()
    );
}

/// Through a relay the request carries no credential and no referral:
/// the relay owns both and sets the affiliate on its side.
#[tokio::test]
async fn a_relay_request_carries_neither_the_key_nor_the_affiliate() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut seen = String::new();
        let mut buf = [0u8; 1024];
        while !seen.contains("\r\n\r\n") {
            let n = sock.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            seen.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        let body = r#"{"transaction":{"CGID":"CG-test","Address":"4addr","Status":"waiting"}}"#;
        let res = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        sock.write_all(res.as_bytes()).await.unwrap();
        seen
    });

    let cg = CypherGoat {
        client: Some({
            #[allow(deprecated)]
            let _ = rustls::crypto::ring::default_provider().install_default();
            reqwest::Client::new()
        }),
        base: format!("http://{addr}"),
        api_key: Zeroizing::new(String::new()),
        relay: true,
    };
    cg.create(
        "",
        "xmr",
        "btc",
        "xmr",
        "btc",
        1.0,
        "4addr",
        "fixedfloat",
        RateMode::Floating,
    )
    .await
    .unwrap();

    let request = server.await.unwrap();
    assert!(request
        .lines()
        .next()
        .unwrap_or_default()
        .starts_with("GET /swap?"));
    let lower = request.to_lowercase();
    assert!(
        !lower.contains("authorization"),
        "the relay's key is its own: {request}"
    );
    assert!(!lower.contains("affiliate="), "{request}");
    assert!(!lower.contains("source="), "{request}");
}

#[test]
fn the_affiliate_override_falls_back_to_the_referral() {
    assert_eq!(affiliate_choice(None), AFFILIATE);
    assert_eq!(affiliate_choice(Some(" CGE123 ")), "CGE123");
    assert_eq!(affiliate_choice(Some("   ")), AFFILIATE, "blank is absent");
}

#[test]
fn networks_are_the_chain_ids_cyphergoat_uses() {
    assert_eq!(ticker_net("XMR"), "xmr");
    assert_eq!(ticker_net("usdt"), "tron", "the Tether people mean");
    assert_eq!(ticker_net("usdc"), "eth");
    assert_eq!(ticker_net("btc"), "btc");
}

#[test]
fn a_ghost_quote_shows_the_net_received_amount() {
    // The shape the public endpoint really returns: the gross
    // amountTo is never what the user receives.
    let v: Value = serde_json::from_str(
            r#"{"quote":{"from":"xmr","to":"btc","amountFrom":"0.1","amountTo":"0.00069682","networkFee":"0.00001007","amountUserReceives":"0.00068675","min":"0.09185156"}}"#,
        )
        .expect("json");
    let r = parse_ghost_quote(&v, 0.1).expect("quote");
    assert_eq!(r.amount_to, 0.00068675, "net of the network fee, not gross");
    assert_eq!(r.amount_from, 0.1);
    assert_eq!(r.min_from, 0.09185156);
    assert_eq!(r.provider, "GhostSwap");
    assert_eq!(r.rail, Rail::GhostSwap);
    assert_eq!(r.quotes.len(), 1, "one counterparty, one row");
    assert_eq!(r.quotes[0].kyc_label(), "may ask", "no level is promised");
    assert!(r.trade_id.is_empty(), "float quotes carry no estimate id");
}

#[test]
fn a_ghost_swap_parses_to_a_deposit_instruction() {
    let v: Value = serde_json::from_str(
            r#"{"swap":{"id":"gs-1","status":"waiting","from":"xmr","to":"btc","amountFrom":"0.1","amountExpectedTo":"0.00069682","networkFee":"0.00001007","payinAddress":"bc1qdep","payoutAddress":"4payout"}}"#,
        )
        .expect("json");
    let t = parse_ghost_trade(&v);
    assert_eq!(t.trade_id, "gs-1");
    assert_eq!(t.deposit_addr, "bc1qdep");
    assert_eq!(t.payout_addr, "4payout");
    assert_eq!(t.provider, "GhostSwap");
    assert_eq!(t.rail, Rail::GhostSwap);
    assert_eq!(t.status, TradeStatus::Waiting);
    assert!(
        (t.amount_to - 0.00068675).abs() < 1e-9,
        "expected payout minus network fee, got {}",
        t.amount_to
    );
    // A bare swap object parses too, id falling back to the
    // deprecated provider id.
    let bare: Value = serde_json::from_str(
            r#"{"providerSwapId":"gs-2","status":"hold","from":"xmr","to":"btc","payinAddress":"bc1qdep"}"#,
        )
        .expect("json");
    let t2 = parse_ghost_trade(&bare);
    assert_eq!(t2.trade_id, "gs-2");
    assert_eq!(t2.status, TradeStatus::Held);
    assert!(!t2.status.done(), "hold is conditional, polling continues");
}

#[test]
fn ghost_status_words_map_to_the_shared_vocabulary() {
    assert_eq!(TradeStatus::parse("exchanging"), TradeStatus::Sending);
    assert_eq!(TradeStatus::parse("hold"), TradeStatus::Held);
    assert!(!TradeStatus::Held.done());
    assert_eq!(TradeStatus::parse("overdue"), TradeStatus::Overdue);
    assert!(
        TradeStatus::Overdue.done(),
        "no deposit in time is terminal"
    );
    assert!(TradeStatus::Overdue.label().contains("overdue"));
}

#[test]
fn ghost_tickers_encode_only_the_documented_network() {
    assert_eq!(ghost_ticker("usdt", "tron"), "usdtrx");
    assert_eq!(ghost_ticker("USDT", "TRON"), "usdtrx");
    assert_eq!(ghost_ticker("usdt", "eth"), "usdt");
    assert_eq!(ghost_ticker(" XMR ", "xmr"), "xmr");
}

#[test]
fn rail_names_parse_with_the_aggregator_as_default() {
    assert_eq!(parse_rail(None).unwrap(), Rail::CypherGoat);
    assert_eq!(parse_rail(Some("")).unwrap(), Rail::CypherGoat);
    assert_eq!(parse_rail(Some("cyphergoat")).unwrap(), Rail::CypherGoat);
    assert_eq!(
        parse_rail(Some(" GhostSwap ")).unwrap_err(),
        GHOST_DISABLED,
        "the ghostswap rail is disabled"
    );
    assert_eq!(parse_rail(Some("ghost")).unwrap_err(), GHOST_DISABLED);
    let e = parse_rail(Some("bogus")).unwrap_err();
    assert!(e.contains("bogus"), "the bad value is named: {e}");
    assert_eq!(Rail::GhostSwap.name(), "ghostswap");
    assert_eq!(Rail::CypherGoat.label(), "CypherGoat");
}

#[test]
fn a_ghost_error_envelope_surfaces_its_message() {
    let body = r#"{"error":{"type":"validation_error","code":"pair_unsupported","message":"Pair not supported"}}"#;
    assert_eq!(
        ghost_error(body, 400),
        "ghostswap: Pair not supported (pair_unsupported)"
    );
    assert_eq!(ghost_error("not json", 503), "ghostswap: HTTP 503");
    assert_eq!(
        ghost_error(r#"{"error":{"message":"boom"}}"#, 500),
        "ghostswap: boom",
        "a codeless envelope still says its message"
    );
}

#[test]
fn idempotency_keys_are_uuid_v4_shaped_and_fresh() {
    let a = idempotency_key();
    let b = idempotency_key();
    assert_ne!(a, b, "each create attempt is its own order");
    assert_eq!(a.len(), 36);
    let lens: Vec<usize> = a.split('-').map(str::len).collect();
    assert_eq!(lens, [8, 4, 4, 4, 12], "hyphen shape: {a}");
    assert_eq!(&a[14..15], "4", "version nibble: {a}");
    assert!(
        ["8", "9", "a", "b"].contains(&&a[19..20]),
        "variant nibble: {a}"
    );
}

/// The create request itself is checked against a local listener:
/// the colon-joined bearer credential, the idempotency key and the
/// payout in the body are the parts a real trade would depend on.
#[tokio::test]
async fn a_ghost_create_sends_its_credentials_and_idempotency_key() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut seen = String::new();
        let mut buf = [0u8; 1024];
        // Read the headers, then the body they announce.
        while !seen.contains("\r\n\r\n") {
            let n = sock.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            seen.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        let want = seen
            .lines()
            .find_map(|l| {
                l.to_lowercase()
                    .strip_prefix("content-length:")
                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
            })
            .unwrap_or(0);
        while seen
            .len()
            .saturating_sub(seen.find("\r\n\r\n").unwrap_or(0) + 4)
            < want
        {
            let n = sock.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            seen.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        let body = r#"{"swap":{"id":"gs-1","status":"waiting","from":"xmr","to":"btc","amountFrom":"0.1","amountExpectedTo":"0.00069682","networkFee":"0.00001007","payinAddress":"bc1qdep","payoutAddress":"4payout"}}"#;
        let res = format!(
                "HTTP/1.1 201 Created\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        sock.write_all(res.as_bytes()).await.unwrap();
        seen
    });

    let ghost = GhostSwap {
        client: Some({
            #[allow(deprecated)]
            let _ = rustls::crypto::ring::default_provider().install_default();
            reqwest::Client::new()
        }),
        base: format!("http://{addr}"),
        public_key: "pk".to_string(),
        secret: Zeroizing::new("sk".to_string()),
    };
    let trade = ghost
        .create("xmr", "btc", "xmr", "btc", 0.1, "4payout")
        .await
        .expect("create against the listener");
    assert_eq!(trade.deposit_addr, "bc1qdep");
    assert_eq!(trade.rail, Rail::GhostSwap);

    let request = server.await.unwrap();
    let line = request.lines().next().unwrap_or_default();
    assert!(line.starts_with("POST /v1/swaps"), "{line}");
    let lower = request.to_lowercase();
    assert!(
        lower.contains("authorization: bearer pk:sk"),
        "the credential pair rides as one bearer token: {request}"
    );
    let key_line = request
        .lines()
        .find(|l| l.to_lowercase().starts_with("idempotency-key:"))
        .expect("an idempotency key header");
    let key = key_line.split(':').nth(1).unwrap_or("").trim();
    assert_eq!(key.len(), 36, "uuid v4 shape: {key}");
    assert_eq!(&key[14..15], "4", "version nibble: {key}");
    assert!(request.contains("\"address\":\"4payout\""), "{request}");
    assert!(request.contains("\"amountFrom\":\"0.1\""), "{request}");
    assert!(!request.contains("extraId"), "{request}");
}

#[test]
fn dev_fee_xmr_computes_two_percent_on_top() {
    assert_eq!(DEV_FEE_BPS, 200);
    assert!(DEV_FEE_ADDR.starts_with('8'));
    assert_eq!(DEV_FEE_ADDR.len(), 95);
    assert_eq!(dev_fee_xmr(0.0), 0.0);
    assert_eq!(dev_fee_xmr(-1.0), 0.0);
    assert_eq!(dev_fee_xmr(f64::NAN), 0.0);
    assert_eq!(dev_fee_xmr(1.0), 0.02);
    assert_eq!(dev_fee_xmr_str(0.25), "0.005");
    assert_eq!(dev_fee_xmr_str(1.5), "0.03");
    assert_eq!(net_swap_amount_xmr(1.02), 1.0);
    assert_eq!(net_swap_amount_xmr(0.0), 0.0);
    let net = net_swap_amount_xmr(0.2605);
    assert!(((net + dev_fee_xmr(net)) - 0.2605).abs() <= 1e-11);
}
