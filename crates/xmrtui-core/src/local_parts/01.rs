
#[allow(dead_code)]
fn launchd_plist(network: &str, exe: &Path, config: &Path) -> Result<String, String> {
    let network = validate_network(network)?;
    let exe_s = exe.display().to_string();
    let cfg_s = config.display().to_string();
    reject_control_chars("executable path", &exe_s)?;
    reject_control_chars("config path", &cfg_s)?;
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
  <key>Label</key>\n\
  <string>{}</string>\n\
  <key>ProgramArguments</key>\n\
  <array>\n\
    <string>{}</string>\n\
    <string>{CHILD_FLAG}</string>\n\
    <string>{}</string>\n\
    <string>{}</string>\n\
  </array>\n\
  <key>RunAtLoad</key>\n\
  <true/>\n\
  <key>KeepAlive</key>\n\
  <dict>\n\
    <key>SuccessfulExit</key>\n\
    <false/>\n\
  </dict>\n\
</dict>\n\
</plist>\n",
        xml_escape(&launchd_label(network)),
        xml_escape(&exe_s),
        xml_escape(network),
        xml_escape(&cfg_s),
    ))
}

#[allow(dead_code)]
pub fn windows_task_name(network: &str) -> String {
    format!("xmrtui-cuprate-{}", network.to_lowercase())
}

#[allow(dead_code)]
pub fn windows_cmd_path(network: &str) -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xmrtui")
        .join(format!("cuprate-{}.cmd", network.to_lowercase()))
}

#[allow(dead_code)]
fn windows_cmd_script(network: &str, exe: &Path, config: &Path) -> Result<String, String> {
    let network = validate_network(network)?;
    let exe_s = exe.display().to_string();
    let cfg_s = config.display().to_string();
    validate_cmd_arg("executable path", &exe_s)?;
    validate_cmd_arg("config path", &cfg_s)?;
    Ok(format!(
        "@echo off\r\n\"{exe_s}\" {CHILD_FLAG} {network} \"{cfg_s}\"\r\n",
    ))
}

/// Whether something already answers on the node's RPC address — the cheap
/// way to tell a running node from a missing one without asking systemd.
pub fn rpc_answers(url: &str) -> bool {
    port_answers(url)
}

fn port_answers(url: &str) -> bool {
    use std::net::ToSocketAddrs as _;
    let Some((host, port)) = crate::tor::url_host_port(url) else {
        return false;
    };
    let Ok(addrs) = (host.as_str(), port).to_socket_addrs() else {
        return false;
    };
    for addr in addrs {
        if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok() {
            return true;
        }
    }
    false
}

/// The unit text. `ExecStart` is this binary in child mode, on the same
/// network and config a manual start would use.
#[cfg(any(target_os = "linux", test))]
fn service_unit(network: &str, exe: &Path, config: &Path) -> Result<String, String> {
    let network = validate_network(network)?;
    Ok(format!(
        "[Unit]\n\
Description=xmrtui local Cuprate node ({network})\n\
After=network-online.target\n\
Wants=network-online.target\n\
\n\
[Service]\n\
Type=simple\n\
ExecStart={} {CHILD_FLAG} {network} {}\n\
Restart=on-failure\n\
RestartSec=5\n\
\n\
[Install]\n\
WantedBy=default.target\n",
        exec_arg(&exe.display().to_string())?,
        exec_arg(&config.display().to_string())?,
    ))
}

/// Validate a parsed Cuprate [`Config`] before launching:
/// - `rpc.unrestricted.address` MUST be a loopback IP (never exposed on LAN/WAN).
/// - In `tor only` mode, clearnet P2P MUST NOT run unproxied unless
///   `p2p.clear_net.proxy` is configured.
fn validate_child_config(cfg: &Config, tor_mode: crate::tor::Mode) -> Result<(), String> {
    if !cfg.rpc.unrestricted.address.is_loopback() {
        return Err(format!(
            "refusing to bind unrestricted RPC to non-loopback address {}; use 127.0.0.1 or ::1",
            cfg.rpc.unrestricted.address
        ));
    }
    if tor_mode == crate::tor::Mode::Only {
        let proxy = serde_json::to_value(&cfg.p2p.clear_net.proxy)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        if proxy.trim().is_empty() {
            return Err(
                "tor only: refusing to start embedded Cuprate node with clearnet P2P — configure p2p.clear_net.proxy = \"Tor\" (or a SOCKS5 proxy) in cuprate.toml, or /set tor on"
                    .to_string(),
            );
        }
    }
    Ok(())
}

/// If this process was started as the node child, run it and return the exit
/// code. Returns `None` for a normal UI start. `main` calls this before any
/// terminal setup.
pub fn child_entry() -> Option<i32> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if args.first().map(|a| a == CHILD_FLAG) != Some(true) {
        return None;
    }
    if args.len() != 3 {
        eprintln!("usage: xmrtui {CHILD_FLAG} <network> <config>");
        return Some(2);
    }
    let network = args[1].to_string_lossy().into_owned();
    let config = PathBuf::from(&args[2]);
    Some(run_child(&network, &config))
}

fn run_child(network: &str, config_path: &Path) -> i32 {
    // Same private default as cuprated's own binary: node keys and the
    // address book are not for other local users to read.
    #[cfg(unix)]
    // SAFETY: `umask` is process-global and `run_child` is the single-threaded
    // child entry point before the Tokio runtime or any worker threads start.
    unsafe {
        libc::umask(0o027);
    }
    let mut cfg = match Config::read_from_path(config_path) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("cuprate config {}: {e}", config_path.display());
            return 1;
        }
    };
    if let Err(e) = validate_child_config(&cfg, crate::tor::mode()) {
        eprintln!("cuprate config {}: {e}", config_path.display());
        return 1;
    }
    cfg.network = match network.parse() {
        Ok(net) => net,
        Err(_) => {
            eprintln!("unknown cuprate network: {network}");
            return 1;
        }
    };
    // Cuprate appends the network to these paths itself.
    cfg.fs.fast_data_directory = data_root();
    cfg.fs.slow_data_directory = data_root();
    cfg.fs.cache_directory = data_root().join("cache");
    // Seed and point cuprate-address-book at our static ban list (MRL v2 / Spruce Creek)
    // unless the caller explicitly supplied CUPRATE_BAN_LIST.
    if std::env::var_os("CUPRATE_BAN_LIST").is_none() {
        match write_ban_list_if_missing() {
            Ok(ban_path) => std::env::set_var("CUPRATE_BAN_LIST", &ban_path),
            Err(e) => eprintln!("cuprate ban list: {e}"),
        }
    }
    cuprated::config::resolve_max_memory(&mut cfg);
    cuprated::logging::init_logging(&cfg);

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("cuprate runtime: {e}");
            return 1;
        }
    };
    rt.block_on(async move {
        let node = match Node::launch(cfg).await {
            Ok(node) => node,
            Err(e) => {
                eprintln!("cuprate launch: {e:#}");
                return 1;
            }
        };
        eprintln!("cuprate node up ({network})");
        shutdown_signal().await;
        eprintln!("cuprate node stopping");
        node.shutdown();
        node.wait_for_shutdown().await;
        0
    })
}

#[cfg(unix)]
async fn shutdown_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = match signal(SignalKind::terminate()) {
        Ok(term) => term,
        Err(e) => {
            eprintln!("cuprate signal handler: {e}");
            std::future::pending::<()>().await;
            return;
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

pub struct LocalNode {
    child: Option<Child>,
    pub rpc_url: String,
    /// When this child answered on its RPC port. The pane reads it to say
    /// how long a node has been up without an answer, which is the only
    /// thing that tells a slow first start apart from a stuck one.
    pub started: std::time::Instant,
}

impl LocalNode {
    /// Gracefully stop the local node child process asynchronously, waiting
    /// up to 10 seconds for it to flush and exit before force-killing.
    pub async fn shutdown(mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        terminate(&mut child);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => tokio::time::sleep(Duration::from_millis(100)).await,
                Err(_) => break,
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Launch the local node as a child of this process. Returns once its RPC
/// port answers; sync continues in the background. Stagenet is minutes;
/// mainnet is a multi-day, ~200-300 GB sync.
pub async fn launch(network: &str) -> Result<LocalNode, String> {
    let network = validate_network(network)?;
    let config = write_config_if_missing()?;
    let cfg = Config::read_from_path(&config)
        .map_err(|e| format!("cuprate config {}: {e}", config.display()))?;
    validate_child_config(&cfg, crate::tor::mode())?;

    let url = rpc_url(network);
    if port_answers(&url) {
        return Err(format!(
            "a node already answers on {url} — stop it first before launching a new local node"
        ));
    }

    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let log_path = state_log_path(network);
    if let Some(dir) = log_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    }
    rotate_log(&log_path, LOG_MAX_BYTES);
    prune_log_dir(&node_log_dir(network), NODE_LOGS_MAX_BYTES);
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| format!("open {}: {e}", log_path.display()))?;
    let log_err = log
        .try_clone()
        .map_err(|e| format!("clone {}: {e}", log_path.display()))?;

    let mut cmd = Command::new(exe);
    cmd.arg(CHILD_FLAG)
        .arg(network)
        .arg(&config)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));
    // The node must not outlive the UI. Without this a `kill -9` on the TUI
    // leaves a full node syncing in the background with no way to reach it.
    // `PR_SET_PDEATHSIG` is a Linux kernel feature (Android included);
    // elsewhere the drop path handles the normal exit and a hard kill may
    // leave the child running.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `pre_exec` runs in the forked child before `exec`; `prctl`
        // is async-signal-safe and the closure only reads `errno` on failure.
        unsafe {
            cmd.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn().map_err(|e| format!("spawn node: {e}"))?;

    // The probe has to use the address the child will bind, not the default:
    // a custom port in the config file would otherwise look like a start that
    // never came up.
    let (probe_host, probe_port) = crate::tor::url_host_port(&url)
        .unwrap_or_else(|| ("127.0.0.1".to_string(), rpc_port(network)));
    let deadline = tokio::time::Instant::now() + START_WAIT;
    loop {
        // A child that died (bad config, port taken, corrupt DB) must be
        // reported now, not after the full startup wait.
        if let Ok(Some(status)) = child.try_wait() {
            let tail = log_tail(&log_path);
            return Err(format!(
                "local node exited ({status}) before its RPC came up: {tail}"
            ));
        }
        if tokio::time::timeout(
            Duration::from_millis(500),
            tokio::net::TcpStream::connect((probe_host.as_str(), probe_port)),
        )
        .await
        .is_ok_and(|r| r.is_ok())
        {
            return Ok(LocalNode {
                child: Some(child),
                rpc_url: url,
                started: std::time::Instant::now(),
            });
        }
        if tokio::time::Instant::now() >= deadline {
            terminate(&mut child);
            let tail = log_tail(&log_path);
            return Err(format!(
                "local node RPC did not answer on {url} within {}s: {tail}",
                START_WAIT.as_secs()
            ));
        }
        tokio::time::sleep(START_POLL).await;
    }
}

/// The child's stdout log is appended to across runs, so it needs a cap of
/// its own: a node left running for months would otherwise grow it without
/// bound. Rotating at launch is enough — that is the only time this file is
/// opened for writing, and the pane reads the tail of the new file.
const LOG_MAX_BYTES: u64 = 8 * 1024 * 1024;

fn rotated_log_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    PathBuf::from(name)
}

/// Keep one previous log next to the current one once it passes `max` bytes.
/// A failed rename is not fatal: the node still starts, the file just keeps
/// growing until the next launch.
fn rotate_log(path: &Path, max: u64) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if meta.len() <= max {
        return;
    }
    let backup = rotated_log_path(path);
    let _ = std::fs::remove_file(&backup);
    let _ = std::fs::rename(path, &backup);
}

/// Cuprated's own tracing files, next to the chain data it was given. A
/// fast sync logs every batch at debug and can write gigabytes in a day, so
/// the count limit in its config is not enough on its own. This is where the
/// service's steps are read from: its stdout belongs to the journal.
pub fn node_log_dir(network: &str) -> PathBuf {
    if network.eq_ignore_ascii_case("mainnet") {
        data_root().join("logs")
    } else {
        data_root().join(network.to_lowercase()).join("logs")
    }
}

const NODE_LOGS_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// Delete the oldest tracing files once the directory as a whole passes
/// `max_total`. Called only at launch, while no node is writing to them.
fn prune_log_dir(dir: &Path, max_total: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let at = meta.modified().ok()?;
            Some((at, meta.len(), entry.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    if total <= max_total {
        return;
    }
    files.sort_by_key(|(at, _, _)| *at);
    for (_, len, path) in files {
        if total <= max_total {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

/// Last few kilobytes of the child log, for an error the user can act on.
fn log_tail(path: &Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = file.seek(SeekFrom::Start(len.saturating_sub(4096)));
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).trim().to_string()
}

fn terminate(child: &mut Child) {
    #[cfg(unix)]
    {
        // SAFETY: SIGTERM has the default action for a process this app owns.
        unsafe {
            libc::kill(child.id() as i32, libc::SIGTERM);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
    }
}

impl Drop for LocalNode {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        terminate(&mut child);
        // Reap off the UI thread: shutdown can take a moment while the
        // database flushes, and the event loop must not freeze for it. If
        // the process exits first, PDEATHSIG takes care of the child.
        std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                match child.try_wait() {
                    Ok(Some(_)) => return,
                    Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                    Err(_) => break,
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        });
    }
}
