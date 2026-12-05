//! Local Cuprate node, run as a child process of this binary.
//!
//! One binary, two processes: when a local node starts, `xmrtui` re-executes
//! itself with [`CHILD_FLAG`] and the child runs `cuprated::Node::launch`. The
//! UI process keeps only the [`std::process::Child`] handle, so the node has
//! its own memory, its own panic surface and a clean SIGTERM shutdown.
//!
//! Linking this module makes the binary AGPL-3.0 (cuprated lives under
//! `binaries/` of the Cuprate repository).
//!
//! The wallet talks to the node over its own localhost RPC, so the exact same
//! `Daemon` client is used for remote and local nodes.

use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

use cuprated::{config::Config, Node};

/// Hidden first argument that turns this binary into the node child.
pub const CHILD_FLAG: &str = "--xmrtui-cuprate-node";

/// How long the parent waits for the child's RPC port before giving up.
/// A first run has to open the database and start P2P, which is slower than
/// a restart on an existing one.
const START_WAIT: Duration = Duration::from_secs(180);

/// Gap between RPC port probes while the child starts.
const START_POLL: Duration = Duration::from_millis(400);

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `$XDG_*` if set, else the usual dotdir under `$HOME`.
fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => home().join(fallback),
    }
}

/// The user-editable node settings. One file for every network: the network
/// and data directories are applied in [`run_child`] at launch, so switching
/// networks never rewrites anything the user edited.
pub fn config_path() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
        .join("xmrtui")
        .join("cuprate.toml")
}

/// The node's own log for this network. Cuprated also keeps daily logs next
/// to its data; this one holds the child's stdout/stderr, including startup
/// failures that happen before tracing is up.
fn state_log_path(network: &str) -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state")
        .join("xmrtui")
        .join(format!("cuprated-{}.log", network.to_lowercase()))
}

/// Chain data root. Cuprate appends the network itself (mainnet stays at the
/// root, stagenet/testnet get a subdirectory), so this keeps the old
/// `~/.xmrtui/cuprate` location without a migration.
fn data_root() -> PathBuf {
    home().join(".xmrtui").join("cuprate")
}

/// Where the chain is kept, for the pane that reports the child.
pub fn data_dir() -> PathBuf {
    data_root()
}

/// The child's own log for `network`, so a line about a stalled start can
/// name the file that explains it.
pub fn log_path(network: &str) -> PathBuf {
    state_log_path(network)
}

/// Minimal settings; everything else stays at Cuprate defaults (unrestricted
/// RPC on 127.0.0.1, default ports per network).
fn write_config_if_missing() -> Result<PathBuf, String> {
    let path = config_path();
    if path.exists() {
        return Ok(path);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    }
    let toml = "\
# Cuprate node settings for xmrtui.
# The network and data directories are set by xmrtui at launch; edit the
# values below, not the paths.
#
# Fast sync checks old blocks against built-in hashes instead of fully
# verifying them. Turning it off makes the initial sync much slower with no
# extra security for the history it covers.
fast_sync = true

[rpc.unrestricted]
address = \"127.0.0.1\"
enable = true

[tracing.stdout]
level = \"info\"
";
    std::fs::write(&path, toml).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(path)
}

/// Cuprate's default unrestricted RPC port per network.
pub fn default_rpc_url(network: &str) -> String {
    format!("http://127.0.0.1:{}", rpc_port(network))
}

fn rpc_port(network: &str) -> u16 {
    if network.eq_ignore_ascii_case("mainnet") {
        18081
    } else if network.eq_ignore_ascii_case("stagenet") {
        38081
    } else {
        28081
    }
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

/// Launch the local node as a child of this process. Returns once its RPC
/// port answers; sync continues in the background. Stagenet is minutes;
/// mainnet is a multi-day, ~200-300 GB sync.
pub async fn launch(network: &str) -> Result<LocalNode, String> {
    let config = write_config_if_missing()?;
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let log_path = state_log_path(network);
    if let Some(dir) = log_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    }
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
    // `PR_SET_PDEATHSIG` is Linux-only; elsewhere the drop path handles the
    // normal exit and a hard kill may leave the child running.
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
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

    let url = default_rpc_url(network);
    let addr = (std::net::Ipv4Addr::LOCALHOST, rpc_port(network));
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
            tokio::net::TcpStream::connect(addr),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_ports_match_cuprates_defaults() {
        assert_eq!(default_rpc_url("Mainnet"), "http://127.0.0.1:18081");
        assert_eq!(default_rpc_url("Stagenet"), "http://127.0.0.1:38081");
        assert_eq!(default_rpc_url("Testnet"), "http://127.0.0.1:28081");
    }
}
