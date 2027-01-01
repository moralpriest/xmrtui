use super::*;

fn tmp(tag: &str) -> PathBuf {
    std::env::temp_dir()
        .join(format!(
            "xmrtui-tor-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ))
        .join("tor")
}

#[test]
fn mode_parses_and_round_trips() {
    assert_eq!(Mode::parse("on"), Some(Mode::On));
    assert_eq!(Mode::parse(" ONLY "), Some(Mode::Only));
    assert_eq!(Mode::parse("off"), Some(Mode::Off));
    assert_eq!(Mode::parse("maybe"), None);
    let path = tmp("mode");
    assert_eq!(mode_in(&path), Mode::Off, "missing file means off");
    set_mode_in(&path, Mode::Only).expect("save");
    assert_eq!(mode_in(&path), Mode::Only);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    set_mode_in(&path, Mode::On).expect("save");
    assert_eq!(mode_in(&path), Mode::On);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn urls_parse_scheme_host_port() {
    assert_eq!(
        url_host_port("http://abc.onion:18081"),
        Some(("abc.onion".into(), 18081))
    );
    assert_eq!(
        url_host_port("https://node.example/"),
        Some(("node.example".into(), 443))
    );
    assert_eq!(
        url_host_port("http://node.example:18089"),
        Some(("node.example".into(), 18089))
    );
    assert!(is_onion("http://abc.onion:18081"));
    assert!(!is_onion("http://abc.onion.example:18081"));
}

#[test]
fn loopback_rejects_lookalike_hostnames() {
    assert!(is_loopback_host("localhost"));
    assert!(is_loopback_host("LOCALHOST"));
    assert!(is_loopback_host("127.0.0.1"));
    assert!(is_loopback_host("127.0.0.2"));
    assert!(is_loopback_host("::1"));
    assert!(is_loopback_host("[::1]"));
    assert!(!is_loopback_host("127.attacker.com"));
    assert!(!is_loopback_host("127.0.0.1.nip.io"));
    assert!(!is_loopback_host("127.0.0.1.evil.tld"));
    assert!(!is_loopback_host("localhost.evil.com"));
    assert_eq!(local_port("127.attacker.com:9050"), None);
    assert_eq!(local_port("127.0.0.1.nip.io:9050"), None);
}

/// Tor writes its progress as a log line; the pane reads the last one
/// so a bootstrapping proxy is not mistaken for a ready one.
#[test]
fn bootstrap_reads_tors_own_progress_line() {
    assert_eq!(
        parse_bootstrap(
            "Dec 04 12:00:00.000 [notice] Bootstrapped 45% (loading_descriptors): Loading relays"
        ),
        Some(Bootstrap {
            percent: 45,
            phase: "loading_descriptors".to_string()
        })
    );
    let done = parse_bootstrap("Bootstrapped 100% (done): Done").expect("a reading");
    assert!(done.done());
    assert_eq!(
        parse_bootstrap("Opened Socks listener on 127.0.0.1:9050"),
        None
    );
    assert_eq!(parse_bootstrap("Bootstrapped 150% (nonsense): ?"), None);
}

/// `/tor off` may only end a process this app spawned: a pid that is
/// not a tor on our data directory is somebody else's.
#[test]
fn only_tors_process_is_ours_to_stop() {
    // The test binary's command line names neither tor nor our dir.
    assert_eq!(owns(std::process::id() as i32), Some(false));
    assert_eq!(owns(0), None);
    assert_eq!(owns(i32::MAX), None);
}

/// Only a proxy on this machine is the app's to start; a SOCKS
/// endpoint on another host is that host's business.
#[test]
fn only_a_loopback_socks_is_started_here() {
    assert_eq!(local_port("127.0.0.1:9050"), Some(9050));
    assert_eq!(local_port("localhost:9150"), Some(9150));
    assert_eq!(local_port("[::1]:9050"), Some(9050));
    assert_eq!(local_port("10.0.0.5:9050"), None);
    assert_eq!(local_port("127.0.0.1:http"), None);
    assert_eq!(local_port("9050"), None);
}

#[tokio::test]
async fn off_refuses_onion_only_refuses_clearnet() {
    let err = dial_with("http://abc.onion:18081", Mode::Off, "127.0.0.1:1")
        .await
        .expect_err("off should refuse");
    assert!(err.contains("/set tor on"), "{err}");

    let err = dial_with("http://node.example:18081", Mode::Only, "127.0.0.1:1")
        .await
        .expect_err("only should refuse clearnet");
    assert!(err.contains("clearnet"), "{err}");

    // Lookalike 127.* domains must NOT bypass tor-only mode.
    let err = dial_with("http://127.attacker.com:18081", Mode::Only, "127.0.0.1:1")
        .await
        .expect_err("127.attacker.com must be refused in Mode::Only");
    assert!(err.contains("clearnet"), "{err}");

    let err = dial_with("http://127.0.0.1.nip.io:18081", Mode::Only, "127.0.0.1:1")
        .await
        .expect_err("127.0.0.1.nip.io must be refused in Mode::Only");
    assert!(err.contains("clearnet"), "{err}");

    // A local daemon never leaves the machine, so it is not a leak.
    assert_eq!(
        dial_with("http://127.0.0.1:18081", Mode::Only, "127.0.0.1:1")
            .await
            .unwrap(),
        "http://127.0.0.1:18081"
    );
    assert_eq!(
        dial_with("http://localhost:18081", Mode::Only, "127.0.0.1:1")
            .await
            .unwrap(),
        "http://localhost:18081"
    );
    assert_eq!(
        dial_with("http://[::1]:18081", Mode::Only, "127.0.0.1:1")
            .await
            .unwrap(),
        "http://[::1]:18081"
    );
    assert_eq!(
        dial_with("http://node.example:18081", Mode::On, "127.0.0.1:1")
            .await
            .unwrap(),
        "http://node.example:18081"
    );
}

/// With Tor off no proxy exists to check, so a swap must not be held
/// up looking for one.
#[tokio::test]
async fn a_swap_needs_no_proxy_when_tor_is_off() {
    assert!(reachable_with(Mode::Off, "127.0.0.1:1").await.is_ok());
}

/// The preflight a swap runs before its request names the stopped
/// proxy, so the user does not wait out the client's timeout for it.
#[tokio::test]
async fn a_stopped_proxy_is_named_before_a_swap() {
    // Bind then drop, so the port is almost certainly closed.
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let err = reachable_with(Mode::On, &format!("127.0.0.1:{}", addr.port()))
        .await
        .expect_err("closed port");
    assert!(err.contains("(is tor running?)"), "{err}");
}

#[tokio::test]
async fn a_dead_proxy_is_named_at_dial_time() {
    // Bind then drop, so the port is almost certainly closed.
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let err = dial_with(
        "http://dead-proxy-test.onion:18081",
        Mode::On,
        &format!("127.0.0.1:{}", addr.port()),
    )
    .await
    .expect_err("no proxy");
    assert!(err.contains("is tor running?"), "{err}");
    // The UI keys its "tor not running" hint off this, not the prose.
    assert!(proxy_missing(&err), "{err}");
    // An onion that answered with a refuse through a live proxy is a
    // different failure and must not be blamed on Tor.
    assert!(!proxy_missing("socks: connection refused"));
}

/// The shape of Tor's SOCKS listener: no-auth greeting, CONNECT by
/// name, then raw bytes. Records what it was asked to reach.
async fn fake_socks(target: String, seen: tokio::sync::mpsc::Sender<(String, u16)>) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut client, _)) = listener.accept().await else {
                return;
            };
            let target = target.clone();
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut greeting = [0u8; 3];
                client.read_exact(&mut greeting).await.ok()?;
                client.write_all(&[5, 0]).await.ok()?;
                let mut head = [0u8; 5];
                client.read_exact(&mut head).await.ok()?;
                assert_eq!(&head[..4], &[5, 1, 0, 3]);
                let mut name = vec![0u8; usize::from(head[4])];
                client.read_exact(&mut name).await.ok()?;
                let mut port = [0u8; 2];
                client.read_exact(&mut port).await.ok()?;
                let port = u16::from_be_bytes(port);
                seen.send((String::from_utf8_lossy(&name).to_string(), port))
                    .await
                    .ok()?;
                let mut upstream = TcpStream::connect(&target).await.ok()?;
                client
                    .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
                    .await
                    .ok()?;
                tokio::io::copy_bidirectional(&mut client, &mut upstream)
                    .await
                    .ok()
            });
        }
    });
    format!("127.0.0.1:{}", addr.port())
}

#[tokio::test]
async fn bridge_tunnels_an_onion_url_through_socks() {
    // The "onion" behind the proxy is a local echo server.
    let echo = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let echo_addr = echo.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = echo.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4];
                if s.read_exact(&mut buf).await.is_ok() {
                    let _ = s.write_all(&buf).await;
                }
            });
        }
    });

    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let proxy = fake_socks(echo_addr.to_string(), tx).await;
    // A distinct name so this test does not reuse a production bridge.
    let base = dial_with("http://bridge-test.onion:18081", Mode::On, &proxy)
        .await
        .expect("bridge");
    assert!(base.starts_with("http://127.0.0.1:"), "{base}");
    let addr = base.trim_start_matches("http://");

    let mut conn = TcpStream::connect(addr).await.unwrap();
    conn.write_all(b"ping").await.unwrap();
    let mut got = [0u8; 4];
    conn.read_exact(&mut got).await.unwrap();
    assert_eq!(&got, b"ping");

    let (host, port) = rx.try_recv().expect("socks saw the destination");
    assert_eq!(host, "bridge-test.onion");
    assert_eq!(port, 18081);

    // Bridges are keyed by (proxy, host:port) and cleared on clear_bridges().
    let (tx2, _rx2) = tokio::sync::mpsc::channel(4);
    let proxy2 = fake_socks(echo_addr.to_string(), tx2).await;
    let base2 = dial_with("http://bridge-test.onion:18081", Mode::On, &proxy2)
        .await
        .expect("second bridge for different proxy");
    assert_ne!(base, base2, "different proxies must not share a bridge");

    clear_bridges();
    assert!(bridges().lock().unwrap().is_empty());
}

#[tokio::test]
async fn unreachable_proxy_fails_the_connection_not_the_caller() {
    // Bind then drop, so the port is almost certainly closed.
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let err = socks_connect(&format!("127.0.0.1:{}", addr.port()), "abc.onion", 18081)
        .await
        .expect_err("no proxy");
    assert!(err.contains("tor socks"), "{err}");
}

const CERT_A: &str = "-----BEGIN CERTIFICATE-----
MIIBZTCCAQygAwIBAgIUDttCAEP5LaLRbrP76jTlNEMox08wCgYIKoZIzj0EAwIw
GDEWMBQGA1UEAwwNeG1ydHVpLXRlc3QtYTAgFw0yNjEyMjIwMjI1NTNaGA8yMTI2
MTEyODAyMjU1M1owGDEWMBQGA1UEAwwNeG1ydHVpLXRlc3QtYTBZMBMGByqGSM49
AgEGCCqGSM49AwEHA0IABOQFtkLI8VeY76Z3GsUahLid/74lUTReU6CaMiQMOFQa
yp0FbKZJk4qAQ6M5X5yBf4kdDIFx3yDGtLhEQM/DgbajMjAwMB0GA1UdDgQWBBQW
CWJ3DKYdpp2rPW0mB5trtLlB8zAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49BAMC
A0cAMEQCIGN+Rvfeq9zP4X2gZFU8bJWLWq+4cuiYPD4pyEknw4YoAiBmMt1YDaUy
jtNrXlxNA+IcZl5DX7WkbotjKgyboQKd/A==
-----END CERTIFICATE-----
";

const CERT_B: &str = "-----BEGIN CERTIFICATE-----
MIIBZjCCAQygAwIBAgIURSxGKI0IpNiLkak8UW+NLr92EpYwCgYIKoZIzj0EAwIw
GDEWMBQGA1UEAwwNeG1ydHVpLXRlc3QtYjAgFw0yNjEyMjIwMjI1NTNaGA8yMTI2
MTEyODAyMjU1M1owGDEWMBQGA1UEAwwNeG1ydHVpLXRlc3QtYjBZMBMGByqGSM49
AgEGCCqGSM49AwEHA0IABCEeOwPcwFyDBc5JcjF3WsVrYlS3T40told5eprEgC6j
k8asC50n9UPgDM7Eg24jePVKmqayOX02JCCOCqTIzOWjMjAwMB0GA1UdDgQWBBQK
PmLFKF3Fh+Wyt1CuVu2UgOfn7DAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49BAMC
A0gAMEUCIQCtvlvdxmkTLB50iKd9MKAVM7bSOiRYXUe5K/BS7r5ZmwIgdAfQsRYi
/2grCX4qX756WtIoy8pFdZj4mpMHSz0TsQ8=
-----END CERTIFICATE-----
";

#[test]
fn pem_bundle_files_yield_every_certificate() {
    let dir = tmp("pem-bundle");
    std::fs::create_dir_all(&dir).unwrap();
    let bundle = dir.join("cert.pem");
    std::fs::write(&bundle, format!("{CERT_A}{CERT_B}")).unwrap();
    let missing = dir.join("missing.pem");
    let certs = load_pem_certs_from_paths(&[missing, bundle], &[]);
    assert_eq!(certs.len(), 2);
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn cert_dirs_are_scanned_and_text_headers_skipped() {
    let dir = tmp("pem-dir");
    std::fs::create_dir_all(dir.join("nested")).unwrap();
    // Android's system store puts `openssl x509 -text` output above
    // the PEM block in each file.
    std::fs::write(
        dir.join("1a2b3c4d.0"),
        format!("Certificate:\n    Data:\n        Version: 3 (0x2)\n{CERT_A}"),
    )
    .unwrap();
    std::fs::write(dir.join("5e6f7a8b.0"), CERT_B).unwrap();
    std::fs::write(
        dir.join("broken.0"),
        "-----BEGIN CERTIFICATE-----\n!!not base64!!\n-----END CERTIFICATE-----\n",
    )
    .unwrap();
    std::fs::write(dir.join("nested").join("skipped.0"), CERT_A).unwrap();
    #[cfg(unix)]
    {
        let target = dir.join("nested").join("linked.pem");
        std::fs::write(&target, CERT_A).unwrap();
        std::os::unix::fs::symlink(&target, dir.join("linked.0")).unwrap();
    }
    let certs = load_pem_certs_from_paths(&[], &[dir.join("absent"), dir.clone()]);
    let expected = if cfg!(unix) { 3 } else { 2 };
    assert_eq!(certs.len(), expected);
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}
