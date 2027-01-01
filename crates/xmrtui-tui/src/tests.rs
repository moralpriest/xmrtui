use super::*;

#[cfg(test)]
mod sound_tests {
    use super::send_tick_wav;

    fn u16_at(bytes: &[u8], at: usize) -> u16 {
        u16::from_le_bytes([bytes[at], bytes[at + 1]])
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
    }

    /// The tick is decoded by an external player, so a malformed header is
    /// silence at the one moment it matters: check the bytes a player reads.
    #[test]
    fn the_send_tick_is_a_valid_short_mono_wav() {
        let wav = send_tick_wav();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32_at(&wav, 4) as usize + 8, wav.len(), "RIFF size");
        assert_eq!(u32_at(&wav, 16), 16, "fmt chunk length");
        assert_eq!(u16_at(&wav, 20), 1, "PCM");
        assert_eq!(u16_at(&wav, 22), 1, "mono");
        assert_eq!(u32_at(&wav, 24), 44_100, "sample rate");
        assert_eq!(u16_at(&wav, 34), 16, "bits per sample");
        let data = u32_at(&wav, 40) as usize;
        assert_eq!(44 + data, wav.len(), "data chunk length");

        // Around 142 ms: short enough to read as a tick, long enough to
        // hear on laptop speakers.
        let secs = (data / 2) as f32 / 44_100.0;
        assert!((0.13..0.16).contains(&secs), "{secs} s");

        let peak = wav[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs())
            .max()
            .unwrap_or(0);
        assert!(peak > 4_000 && peak < 9_000, "peak {peak}");
    }
}

#[cfg(test)]
mod node_file_tests {
    use super::{node_row, node_rows};

    const FILE: &str = "mainnet http://127.0.0.1:18081\nstagenet http://127.0.0.1:38081\n";

    #[test]
    fn a_row_is_read_for_its_own_network_only() {
        assert_eq!(
            node_row(FILE, "mainnet").as_deref(),
            Some("http://127.0.0.1:18081")
        );
        assert_eq!(
            node_row(FILE, "stagenet").as_deref(),
            Some("http://127.0.0.1:38081")
        );
        assert_eq!(node_row(FILE, "testnet"), None);
    }

    #[test]
    fn a_junk_line_is_skipped_not_fatal() {
        let text = "http://no-network\n\nmainnet  http://a:1 \n";
        assert_eq!(node_row(text, "mainnet").as_deref(), Some("http://a:1"));
        assert_eq!(node_row(text, "testnet"), None);
    }

    #[test]
    fn saving_one_network_keeps_the_others() {
        let text = node_rows(FILE, "mainnet", "http://node.example:18089");
        assert_eq!(
            node_row(&text, "mainnet").as_deref(),
            Some("http://node.example:18089")
        );
        assert_eq!(
            node_row(&text, "stagenet").as_deref(),
            Some("http://127.0.0.1:38081")
        );
        assert_eq!(text.matches("mainnet ").count(), 1);
    }

    #[test]
    fn saving_into_an_empty_file_writes_one_row() {
        assert_eq!(
            node_rows("", "testnet", "http://t:1"),
            "testnet http://t:1\n"
        );
    }
}

#[cfg(test)]
mod failover_tests {
    use super::*;

    #[test]
    fn loopback_urls_are_recognised() {
        assert!(loopback_url("http://127.0.0.1:18081"));
        assert!(loopback_url("http://localhost:38081"));
        assert!(loopback_url("http://[::1]:18081"));
        assert!(loopback_url("http://user:pass@127.0.0.1:18081"));
        assert!(!loopback_url("http://node.sethforprivacy.com:18089"));
        assert!(!loopback_url("http://127.example.com:18081"));
    }

    #[test]
    fn fails_over_away_from_the_dead_node_and_local() {
        let dead = "http://node.sethforprivacy.com:18089";
        let sh = Shared::default();
        let got = failover_candidates(
            &sh,
            dead,
            "mainnet",
            "http://127.0.0.1:18081",
            tor::Mode::Off,
        );
        assert!(!got.iter().any(|u| same_node(u, dead)));
        assert!(!got.iter().any(|u| loopback_url(u)));
        assert!(!got.iter().any(|u| tor::is_onion(u)), "tor off: no onion");
        assert!(!got.is_empty());
        // The same dead node with a trailing slash or another case is the
        // same node, not a candidate.
        let got = failover_candidates(
            &sh,
            "HTTP://NODE.SETHFORPRIVACY.COM:18089/",
            "mainnet",
            "http://127.0.0.1:18081",
            tor::Mode::Off,
        );
        assert!(!got.iter().any(|u| u.contains("sethforprivacy")));
    }

    #[test]
    fn onion_candidates_appear_when_tor_is_on() {
        let sh = Shared::default();
        let off = failover_candidates(
            &sh,
            "http://dead:18081",
            "mainnet",
            "http://127.0.0.1:18081",
            tor::Mode::Off,
        );
        let on = failover_candidates(
            &sh,
            "http://dead:18081",
            "mainnet",
            "http://127.0.0.1:18081",
            tor::Mode::On,
        );
        assert!(!off.iter().any(|u| tor::is_onion(u)));
        assert!(on.iter().any(|u| tor::is_onion(u)));
    }

    #[test]
    fn tor_only_keeps_only_onion_candidates() {
        let sh = Shared::default();
        let got = failover_candidates(
            &sh,
            "http://dead:18081",
            "mainnet",
            "http://127.0.0.1:18081",
            tor::Mode::Only,
        );
        assert!(
            !got.is_empty(),
            "mainnet curated list has onion nodes to fail over to"
        );
        assert!(
            got.iter().all(|u| tor::is_onion(u)),
            "tor only mode must never return clearnet failover candidates: {got:?}"
        );
    }

    #[test]
    fn healthy_candidates_come_before_unmeasured_and_errored() {
        let sh = Shared {
            node_health: vec![
                tui::NodeHealth {
                    url: "http://xmr.stormycloud.org:18089".into(),
                    ms: 0,
                    height: 0,
                    error: "timed out".into(),
                },
                tui::NodeHealth {
                    url: "http://node2.monerodevs.org:18089".into(),
                    ms: 90,
                    height: 1,
                    error: String::new(),
                },
                tui::NodeHealth {
                    url: "http://node.monerodevs.org:18089".into(),
                    ms: 30,
                    height: 1,
                    error: String::new(),
                },
            ],
            ..Shared::default()
        };
        let got = failover_candidates(
            &sh,
            "http://dead:18081",
            "mainnet",
            "http://127.0.0.1:18081",
            tor::Mode::Off,
        );
        assert_eq!(got[0], "http://node.monerodevs.org:18089");
        assert_eq!(got[1], "http://node2.monerodevs.org:18089");
        assert_eq!(got.last().unwrap(), "http://xmr.stormycloud.org:18089");
    }

    #[test]
    fn candidates_belong_to_the_networks_own_list() {
        let sh = Shared::default();
        let got = failover_candidates(&sh, "http://dead:18081", "stagenet", "", tor::Mode::Off);
        assert!(got
            .iter()
            .all(|u| u.contains(":38089") || u.contains(":38081")));
        assert!(got.iter().any(|u| u.contains("sethforprivacy.com:38089")));
        assert!(!got.iter().any(|u| u.contains(".onion")));
    }

    #[test]
    fn pool_share_label_handles_short_and_non_ascii_hex() {
        assert_eq!(format_pool_share_label(""), "share ");
        assert_eq!(format_pool_share_label("dead"), "share dead");
        assert_eq!(
            format_pool_share_label("abcdef0123456789"),
            "share abcdef01234…"
        );
        assert_eq!(
            format_pool_share_label("éééééééééééééé"),
            "share ééééééééééé…"
        );
    }

    #[test]
    fn pool_dev_round_triggers_on_job_100_without_skipping() {
        assert!(!next_pool_job_is_dev_round(true, 98));
        assert!(next_pool_job_is_dev_round(true, 99));
        assert!(!next_pool_job_is_dev_round(true, 100));
        assert!(!next_pool_job_is_dev_round(false, 99));
    }

    #[test]
    fn parse_browser_env_splits_on_colons_preserving_spaces() {
        let got = parse_browser_env("/opt/My Browser/bin/browser:firefox::/usr/bin/chromium");
        #[cfg(unix)]
        assert_eq!(
            got,
            vec![
                "/opt/My Browser/bin/browser",
                "firefox",
                "/usr/bin/chromium"
            ]
        );
        #[cfg(not(unix))]
        assert_eq!(
            got,
            vec!["/opt/My Browser/bin/browser:firefox::/usr/bin/chromium"]
        );
    }
}

#[cfg(test)]
mod fiat_poll_tests {
    use super::price_retry_wait;
    use std::time::Duration;

    #[test]
    fn failed_quote_retries_back_off_to_the_normal_poll() {
        assert_eq!(price_retry_wait(0), Duration::from_secs(15));
        assert_eq!(price_retry_wait(1), Duration::from_secs(30));
        assert_eq!(price_retry_wait(2), Duration::from_secs(60));
        assert_eq!(price_retry_wait(3), Duration::from_secs(120));
        assert_eq!(price_retry_wait(4), Duration::from_secs(240));
        assert_eq!(price_retry_wait(5), Duration::from_secs(300));
        assert_eq!(price_retry_wait(50), Duration::from_secs(300));
    }
}

#[cfg(test)]
mod service_key_tests {
    use super::*;
    use std::sync::mpsc;

    /// `s` refusing an install because this app's own node is running must
    /// report and return. The notice takes the same `Shared` mutex the
    /// refusal is decided under, and that mutex is not reentrant: holding it
    /// across the toast parked the event loop for good, so the whole TUI
    /// froze and Ctrl+C was never read.
    #[test]
    fn a_refused_install_reports_without_deadlocking() {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let ctx = Ctx {
                rt: Runtime::new().expect("tokio runtime"),
                shared: Arc::new(Mutex::new(Shared::default())),
                stop: Stop::new(),
                price_wake: Arc::new(tokio::sync::Notify::new()),
                local_on_open: AtomicBool::new(false),
                local_off: true,
            };
            // The child this app started is still alive, so the key has to
            // refuse instead of installing over its port.
            ctx.shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .local_starting = true;
            run_service(&ctx, "mainnet".to_string(), Some("install".to_string()));
            let notice = ctx
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .notice
                .clone();
            let _ = tx.send(notice);
        });
        let notice = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the shared lock was taken twice — the event loop would hang");
        assert!(
            notice.contains("stop this app's local node first"),
            "notice: {notice:?}"
        );
    }

    /// Typing an ETH (`0x…`), BTC (`1…`/`bc1…`), or external XMR (`4…`)
    /// address into the swap payout field must keep digits in `SwPayout`
    /// instead of jumping focus to `SwAmount`.
    #[test]
    fn swap_payout_field_accepts_digits_for_eth_and_other_addresses() {
        let mut app = App::new();
        app.set_pane(Pane::Swap);
        app.swap.from = "xmr".to_string();
        app.swap.to = "eth".to_string();

        app.focus = Some(tui::Focus::SwPayout);
        for c in "0x742d35Cc6634C0532925a3b844Bc454e4438f44e".chars() {
            assert!(
                !swap_amount_digit(&app, c),
                "digit {c:?} in SwPayout must not redirect to SwAmount"
            );
            app.type_char(c);
        }
        assert_eq!(
            app.swap.payout_addr,
            "0x742d35Cc6634C0532925a3b844Bc454e4438f44e"
        );
        assert!(app.swap.amount.is_empty());

        // Digits on ticker fields (SwFrom / SwTo) still jump to SwAmount.
        app.focus = Some(tui::Focus::SwFrom);
        assert!(swap_amount_digit(&app, '0'));
        app.focus = Some(tui::Focus::SwTo);
        assert!(swap_amount_digit(&app, '5'));
    }

    /// A newly created XMR-funded swap fills the send form and signals the
    /// event loop to immediately review and prompt for the wallet password,
    /// whereas a resumed saved trade only pre-fills without jumping tabs.
    #[test]
    fn newly_created_xmr_swap_triggers_send_review_and_password_prompt() {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let mut app = App::new();
        app.unlocked = true;

        let trade = swap::Trade {
            trade_id: "cg-123".to_string(),
            provider: "stealthex".to_string(),
            rail: swap::Rail::CypherGoat,
            rate_mode: swap::RateMode::Floating,
            status: swap::TradeStatus::Waiting,
            ticker_from: "xmr".to_string(),
            ticker_to: "eth".to_string(),
            amount_from: 0.25,
            amount_to: 0.06,
            deposit_addr: "44AFFq5kSiGBoZ4NMDwYtN18obc8AemS33DBLWs3H7otXft3XjrpDtQGv7SqSsaBYBb98uNbr2VBBEt7f2wfn3RVGQBEP3A".to_string(),
            deposit_memo: String::new(),
            payout_addr: "0x742d35Cc6634C0532925a3b844Bc454e4438f44e".to_string(),
        };

        {
            let mut sh = shared.lock().unwrap();
            sh.swap_trade = Some(trade.clone());
            sh.swap_just_created = true;
        }
        assert!(
            refresh_view(&shared, &mut app),
            "newly created XMR swap should immediately trigger send_review"
        );
        assert_eq!(app.s_addr, trade.deposit_addr);
        assert_eq!(app.s_amount, "0.25");
        assert!(app.s_multi);
        assert_eq!(app.s_rows.len(), 2);
        assert_eq!(app.s_rows[0].addr, trade.deposit_addr);
        assert_eq!(app.s_rows[0].amount, "0.25");
        assert_eq!(app.s_rows[1].addr, swap::DEV_FEE_ADDR);
        assert_eq!(app.s_rows[1].amount, "0.005");

        // A resumed trade (swap_just_created == false) must not jump tabs.
        let mut app2 = App::new();
        app2.unlocked = true;
        {
            let mut sh = shared.lock().unwrap();
            sh.swap_trade = Some(trade);
            sh.swap_just_created = false;
        }
        assert!(!refresh_view(&shared, &mut app2));
    }
}
