
    /// A pending send has no block: its broadcast time must not leak into
    /// the CSV as if the transaction had been mined.
    #[test]
    fn csv_leaves_a_pending_sends_time_blank() {
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            1_000,
        );
        w.history.push(HistoryEntry {
            kind: EntryKind::Out,
            height: 0,
            amount: 900,
            tx_hash: [1; 32],
            label: "sent".to_string(),
            subaddress: None,
            time: 1_700_000_000,
            fee: Some(5),
            hex: None,
            note: None,
        });
        let csv = export_csv(&w);
        let row = csv.lines().nth(1).expect("one row");
        let fields: Vec<&str> = row.split(',').collect();
        assert_eq!(fields[3], "", "no height");
        assert_eq!(fields[4], "", "no block time");
    }

    /// `get_outs.bin` and `get_output_distribution.bin` must encode the
    /// `amount`/`amounts` fields as `u64`: monerod tolerates the old
    /// `u8` tag but Cuprate's strict epee parser answers 500, which broke
    /// every send quote against the node this app can run itself.
    #[test]
    fn decoy_requests_encode_amounts_as_u64() {
        use std::future::Future;
        use std::sync::{Arc, Mutex};

        use monero_daemon_rpc::{HttpTransport, MoneroDaemon};
        use monero_wallet::interface::{
            EvaluateUnlocked, InterfaceError, ProvidesUnvalidatedDecoys,
        };

        type Requests = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

        #[derive(Clone, Default)]
        struct Capture(Requests);

        impl HttpTransport for Capture {
            fn post(
                &self,
                route: &str,
                body: Vec<u8>,
                _response_size_limit: Option<usize>,
            ) -> impl Send + Future<Output = Result<Vec<u8>, InterfaceError>> {
                async move {
                    self.0.lock().unwrap().push((route.to_string(), body));
                    if route == "json_rpc" {
                        Ok(b"{}".to_vec())
                    } else {
                        Err(InterfaceError::InternalError("captured".to_string()))
                    }
                }
            }
        }

        let capture = Capture::default();
        let rt = tokio::runtime::Runtime::new().expect("rt");
        rt.block_on(async {
            let daemon = MoneroDaemon::new(capture.clone()).await.expect("daemon");
            let _ =
                <MoneroDaemon<Capture> as ProvidesUnvalidatedDecoys>::ringct_output_distribution(
                    &daemon,
                    0..=1,
                )
                .await;
            let _ = <MoneroDaemon<Capture> as ProvidesUnvalidatedDecoys>::unlocked_ringct_outputs(
                &daemon,
                &[7],
                EvaluateUnlocked::Normal,
            )
            .await;
        });

        let requests = capture.0.lock().unwrap();
        let body = |route: &str| {
            requests
                .iter()
                .find(|(r, _)| r == route)
                .map(|(_, b)| b.clone())
                .unwrap_or_else(|| panic!("no {route} request"))
        };

        let dist = body("get_output_distribution.bin");
        let pos = dist
            .windows(7)
            .position(|w| w == b"amounts")
            .expect("amounts key");
        assert_eq!(dist[pos + 7], 5 | 0x80, "amounts must be a u64 array");
        assert_eq!(dist[pos + 8], 1 << 2, "one amount requested");
        assert_eq!(&dist[pos + 9..pos + 17], &[0u8; 8], "amount 0 as u64");

        let outs = body("get_outs.bin");
        let pos = outs
            .windows(6)
            .position(|w| w == b"amount")
            .expect("amount key");
        assert_eq!(outs[pos + 6], 5, "amount must be a u64");
        assert_eq!(&outs[pos + 7..pos + 15], &[0u8; 8], "amount 0 as u64");
    }
