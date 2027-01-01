use super::*;

#[test]
fn rpc_ports_match_cuprates_defaults() {
    assert_eq!(default_rpc_url("Mainnet"), "http://127.0.0.1:18081");
    assert_eq!(default_rpc_url("Stagenet"), "http://127.0.0.1:38081");
    assert_eq!(default_rpc_url("Testnet"), "http://127.0.0.1:28081");
}

/// Cuprate puts mainnet at the data root and other networks in a
/// subdirectory, so a stagenet chain must not read as a mainnet one.
/// A cache alone is not a chain: it is what an aborted launch leaves.
#[test]
fn a_chain_on_disk_is_detected_per_network() {
    let root = std::env::temp_dir().join(format!("xmrtui-local-chain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("fjall")).unwrap();
    std::fs::create_dir_all(root.join("stagenet")).unwrap();
    assert!(has_chain_at(&root, "mainnet"));
    assert!(has_chain_at(&root, "Mainnet"));
    assert!(
        !has_chain_at(&root, "stagenet"),
        "a directory without fjall is not a synced chain"
    );
    std::fs::create_dir_all(root.join("stagenet").join("fjall")).unwrap();
    assert!(has_chain_at(&root, "stagenet"));
    assert!(!has_chain_at(&root, "testnet"));

    let unsynced = root.join("unsynced");
    std::fs::create_dir_all(unsynced.join("cache")).unwrap();
    assert!(!has_chain_at(&unsynced, "mainnet"));
    let _ = std::fs::remove_dir_all(&root);
}

fn scratch(name: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("xmrtui-local-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("cuprate.toml");
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn every_setting_is_listed_with_its_value() {
    let path = scratch(
        "list",
        "fast_sync = true\n\n[rpc.unrestricted]\naddress = \"127.0.0.1\"\nport = 18081\n",
    );
    let list = settings_at(&path).unwrap();
    let find = |key: &str| list.iter().find(|s| s.key == key).map(|s| s.value.clone());
    assert_eq!(find("fast_sync").as_deref(), Some("true"));
    assert_eq!(
        find("rpc.unrestricted.address").as_deref(),
        Some("\"127.0.0.1\"")
    );
    assert_eq!(find("rpc.unrestricted.port").as_deref(), Some("18081"));
}

#[test]
fn network_and_data_dirs_are_not_offered() {
    let path = scratch(
        "hide",
        "network = \"Mainnet\"\n\n[fs]\nfast_data_directory = \"/tmp/x\"\n",
    );
    let keys: Vec<String> = settings_at(&path)
        .unwrap()
        .into_iter()
        .map(|s| s.key)
        .collect();
    assert!(!keys.iter().any(|k| k == "network" || k.starts_with("fs.")));
}

#[test]
fn editing_a_setting_keeps_the_comments_around_it() {
    let path = scratch(
        "edit",
        "# keep me\nfast_sync = true\n\n[p2p.clear_net]\n# and me\np2p_port = \"Default\"\n",
    );
    set_setting_at(&path, "p2p.clear_net.p2p_port", "18080").unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("# keep me") && text.contains("# and me"));
    let list = settings_at(&path).unwrap();
    assert_eq!(
        list.iter()
            .find(|s| s.key == "p2p.clear_net.p2p_port")
            .map(|s| s.value.as_str()),
        Some("18080")
    );
}

/// The old four-line file is upgraded to the documented one, keeping the
/// values it set; a file without our header is left exactly as it is.
#[test]
fn a_legacy_config_is_upgraded_and_a_hand_written_one_is_not() {
    let legacy = format!(
        "{}fast_sync = false\n\n[rpc.unrestricted]\naddress = \"127.0.0.1\"\nenable = true\n",
        config_header()
    );
    let path = scratch("legacy", &legacy);
    upgrade_legacy_config(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("##     ____"), "documented header:\n{text}");
    let list = settings_at(&path).unwrap();
    let value = |key: &str| list.iter().find(|s| s.key == key).map(|s| s.value.clone());
    assert_eq!(value("fast_sync").as_deref(), Some("false"));
    // A value the old file never set comes from cuprated's documented
    // defaults, so it is there to be seen and edited.
    assert_eq!(
        value("p2p.clear_net.enable_inbound").as_deref(),
        Some("true")
    );
    assert!(list.len() > 10, "every option is listed: {}", list.len());

    let mine = "# mine\nfast_sync = false\n";
    let path = scratch("mine", mine);
    upgrade_legacy_config(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), mine);
}

#[test]
fn a_value_that_is_not_toml_is_refused() {
    let path = scratch("bad", "fast_sync = true\n");
    assert!(set_setting_at(&path, "fast_sync", "yes please").is_err());
    // A quoted string is a value, and a boolean key must reject it later
    // when cuprated reads the file, not here.
    assert!(set_setting_at(&path, "fast_sync", "\"yes\"").is_ok());
}

#[test]
fn overridden_keys_cannot_be_edited_into_the_file() {
    let path = scratch("lock", "network = \"Mainnet\"\n");
    assert!(set_setting_at(&path, "network", "\"Stagenet\"").is_err());
}

#[test]
fn a_custom_rpc_port_moves_the_url_the_parent_probes() {
    let path = scratch(
        "port",
        "[rpc.unrestricted]\naddress = \"127.0.0.1\"\nport = 18099\n",
    );
    let doc = read_doc_at(&path).unwrap();
    assert_eq!(
        url_from_doc(Some(&doc), "Stagenet"),
        "http://127.0.0.1:18099"
    );
    // An empty file is the default: localhost, the network's own port.
    let empty = scratch("empty", "");
    let doc = read_doc_at(&empty).unwrap();
    assert_eq!(
        url_from_doc(Some(&doc), "Testnet"),
        "http://127.0.0.1:28081"
    );
    assert_eq!(url_from_doc(None, "Mainnet"), "http://127.0.0.1:18081");
}

/// A real `get_info` answer from a synced mainnet node, trimmed to the
/// fields the pane reads.
#[test]
fn a_get_info_answer_becomes_the_panes_numbers() {
    let body = r#"{"status":"OK","busy_syncing":false,"database_size":238719635663,
            "height":3821507,"incoming_connections_count":1,
            "outgoing_connections_count":11,"rpc_connections_count":1,
            "synchronized":true,"target_height":0,"tx_pool_size":20,
            "version":"0.1.0-preview-release"}"#;
    let info = parse_info(body).unwrap();
    assert_eq!(info.height, 3_821_507);
    assert_eq!(info.target, 0);
    assert!(info.synced && !info.busy);
    assert_eq!(info.peers(), Some(12));
    assert_eq!(info.db_bytes, 238_719_635_663);
    assert_eq!(info.tx_pool, 20);
    assert_eq!(info.version, "0.1.0-preview-release");

    // cuprated 0.1.0-preview reports the connection counters as
    // placeholders, so its 0s must not read as "no peers".
    let placeholder = r#"{"status":"OK","busy_syncing":false,
            "height":3821507,"incoming_connections_count":0,
            "outgoing_connections_count":0,"rpc_connections_count":0,
            "synchronized":true,"target_height":0,
            "version":"0.1.0-preview-release"}"#;
    let info = parse_info(placeholder).unwrap();
    assert!(info.synced, "still a real sync state");
    assert_eq!(info.peers(), None, "a placeholder is not zero peers");

    // A node that refuses is an error with the status, not a zero.
    assert!(parse_info(r#"{"status":"BUSY"}"#).is_err());
    assert!(parse_info("not json").is_err());
}

/// The unit is the same child the pane drives: this binary, the child
/// flag, the network and the config file, with no shell involved.
#[test]
fn the_service_unit_runs_child_mode_on_the_same_config() {
    let unit = service_unit(
        "Stagenet",
        Path::new("/opt/xmrtui"),
        Path::new("/home/me/.config/xmrtui/cuprate.toml"),
    )
    .unwrap();
    assert!(
            unit.contains(
                "ExecStart=\"/opt/xmrtui\" --xmrtui-cuprate-node stagenet \"/home/me/.config/xmrtui/cuprate.toml\""
            ),
            "{unit}"
        );
    assert!(unit.contains("Restart=on-failure"), "{unit}");
    assert!(unit.contains("WantedBy=default.target"), "{unit}");
    assert_eq!(service_name("Mainnet"), "xmrtui-cuprate-mainnet.service");
}

/// A path with a space stays one argument, and `%` (a systemd specifier)
/// and `$` (an environment variable) are not expanded.
#[test]
fn service_paths_are_quoted_for_systemd() {
    let unit = service_unit(
        "Mainnet",
        Path::new("/home/a b/100%/xmrtui"),
        Path::new("/cfg/$HOME.toml"),
    )
    .unwrap();
    assert!(unit.contains("\"/home/a b/100%%/xmrtui\""), "{unit}");
    assert!(unit.contains("\"/cfg/$$HOME.toml\""), "{unit}");
}

#[test]
fn non_loopback_unrestricted_rpc_is_rejected_for_inline_tables_and_child() {
    let path = scratch("rpc-guard", "[rpc.unrestricted]\naddress = \"127.0.0.1\"\n");
    assert!(set_setting_at(&path, "rpc.unrestricted.address", "\"0.0.0.0\"").is_err());
    assert!(set_setting_at(&path, "rpc.unrestricted.address", "\"127.attacker.com\"").is_err());
    assert!(set_setting_at(
        &path,
        "rpc.unrestricted",
        "{ address = \"0.0.0.0\", port = 18081 }"
    )
    .is_err());
    assert!(set_setting_at(
        &path,
        "rpc",
        "{ unrestricted = { address = \"192.168.1.5\" } }"
    )
    .is_err());
    // Valid loopback inline table is accepted.
    assert!(set_setting_at(
        &path,
        "rpc.unrestricted",
        "{ address = \"::1\", port = 18081 }"
    )
    .is_ok());

    // Child config validation also refuses non-loopback unrestricted RPC.
    let mut cfg = Config::default();
    cfg.rpc.unrestricted.address = std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED);
    assert!(validate_child_config(&cfg, crate::tor::Mode::Off).is_err());
    cfg.rpc.unrestricted.address = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    assert!(validate_child_config(&cfg, crate::tor::Mode::Off).is_ok());
}

#[test]
fn tor_only_blocks_embedded_cuprate_clearnet_p2p() {
    let cfg = Config::default();
    let err = validate_child_config(&cfg, crate::tor::Mode::Only).unwrap_err();
    assert!(err.contains("tor only"), "{err}");
    assert!(err.contains("clearnet P2P"), "{err}");

    // Configuring Tor P2P proxy in cuprate.toml unblocks Mode::Only.
    let path = scratch("tor-p2p", "[p2p.clear_net]\nproxy = \"Tor\"\n");
    let tor_cfg = Config::read_from_path(&path).unwrap();
    assert!(validate_child_config(&tor_cfg, crate::tor::Mode::Only).is_ok());
}

#[test]
fn service_generators_reject_bad_networks_and_metacharacters() {
    assert!(service_unit(
        "mainnet\nExecStart=/bin/sh",
        Path::new("/opt/xmrtui"),
        Path::new("/tmp/c.toml")
    )
    .is_err());
    assert!(launchd_plist(
        "invalid",
        Path::new("/opt/xmrtui"),
        Path::new("/tmp/c.toml")
    )
    .is_err());
    assert!(windows_cmd_script(
        "mainnet",
        Path::new(r"C:\xmrtui\xmrtui.exe"),
        Path::new(r"C:\tmp\a&calc.toml")
    )
    .is_err());
    assert!(windows_cmd_script(
        "mainnet",
        Path::new(r"C:\xmrtui\xmrtui.exe"),
        Path::new("C:\\tmp\\a%PATH%.toml")
    )
    .is_err());
}

/// The start/connect path asks the port, not systemd, whether a node is
/// already up: that call is on the event loop and must stay cheap.
#[test]
fn a_listening_rpc_port_is_recognised() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    assert!(rpc_answers(&format!("http://{addr}")));
    assert!(rpc_answers(&format!("http://localhost:{}", addr.port())));
    drop(listener);
    assert!(!rpc_answers(&format!("http://{addr}")));
}

#[test]
fn the_tracing_stamp_is_cut_before_the_level() {
    assert_eq!(
        strip_stamp("2026-12-05T20:29:56.358772Z  INFO incoming_block{height=7}: added"),
        "INFO incoming_block{height=7}: added"
    );
    assert_eq!(strip_stamp("plain line"), "plain line");
}

/// The append-only child log is capped at launch, keeping one previous
/// copy: an old day's 3.9 GB log must not accumulate run after run.
#[test]
fn a_log_past_the_limit_is_rotated_once() {
    let path = scratch("rotate", "").with_file_name("cuprated-mainnet.log");
    let backup = rotated_log_path(&path);
    std::fs::write(&path, vec![b'x'; 64]).unwrap();

    // Below the limit nothing moves.
    rotate_log(&path, 64);
    assert!(path.exists() && !backup.exists());

    rotate_log(&path, 16);
    assert!(!path.exists(), "the grown log is moved aside");
    assert_eq!(std::fs::read(&backup).unwrap().len(), 64);

    // A second rotation replaces the old copy instead of stacking more.
    std::fs::write(&path, vec![b'y'; 32]).unwrap();
    rotate_log(&path, 16);
    assert_eq!(std::fs::read(&backup).unwrap(), vec![b'y'; 32]);
}

/// Cuprate's own tracing directory is capped by total size, because a
/// debug-level fast sync wrote 3.9 GB in one day despite the file count
/// limit in its config.
#[test]
fn the_node_log_directory_is_capped_by_size() {
    let dir = std::env::temp_dir().join(format!("xmrtui-node-logs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, len) in [
        ("2026-12-05", 64u64),
        ("2026-12-06", 32),
        ("2026-12-07", 16),
    ] {
        std::fs::write(dir.join(name), vec![b'x'; len as usize]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    // 64 + 32 + 16 = 112 bytes; 60 leaves the two newest once the
    // oldest is gone.
    prune_log_dir(&dir, 60);
    assert!(!dir.join("2026-12-05").exists(), "oldest goes first");
    assert!(dir.join("2026-12-06").exists() && dir.join("2026-12-07").exists());

    // Already under the cap: nothing more is touched.
    prune_log_dir(&dir, 1024);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
}

#[test]
fn log_lines_are_the_last_ones_in_order() {
    let path = scratch("log", "");
    let text = (0..20)
        .map(|i| format!("2026-12-05T20:29:56.358772Z  INFO step {i}\n"))
        .collect::<String>();
    std::fs::write(&path, text).unwrap();
    assert_eq!(
        log_lines_at(&path, 3),
        vec!["INFO step 17", "INFO step 18", "INFO step 19"]
    );
}

#[test]
fn generates_valid_macos_and_windows_service_files() {
    let plist = launchd_plist(
        "mainnet",
        Path::new("/usr/local/bin/xmrtui"),
        Path::new("/Users/alice/.config/xmrtui/cuprated.toml"),
    )
    .unwrap();
    assert!(plist.contains("<string>io.xmrtui.cuprate.mainnet</string>"));
    assert!(plist.contains(&format!("<string>{CHILD_FLAG}</string>")));
    assert!(plist.contains("<key>SuccessfulExit</key>"));

    let cmd = windows_cmd_script(
        "mainnet",
        Path::new(r"C:\xmrtui\xmrtui.exe"),
        Path::new(r"C:\Users\alice\AppData\Roaming\xmrtui\cuprated.toml"),
    )
    .unwrap();
    assert!(cmd.contains("\"C:\\xmrtui\\xmrtui.exe\""));
    assert!(cmd.contains(CHILD_FLAG));
    assert!(cmd.contains("mainnet"));
}
