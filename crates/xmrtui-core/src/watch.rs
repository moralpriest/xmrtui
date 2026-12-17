//! Watch-only background sync and desktop payment notifications.
//!
//! Runs as a one-shot CLI mode (`xmrtui --watch-sync`) driven by a systemd
//! user timer (or cron). By design it **refuses spending wallets**: only a
//! watch-only wallet (private view key + public spend key) is allowed, so
//! an unattended background job can never touch or expose spend keys.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use rand_core::{OsRng, RngCore};
use zeroize::Zeroizing;

use crate::session::{
    daemon_url_from_env, network_from_name, password_from_env, wallet_path_from_env, Session,
    DEFAULT_BATCH,
};
use crate::wallet;

/// CLI flag that enters one-shot watch-only sync mode before any terminal setup.
pub const WATCH_FLAG: &str = "--watch-sync";

/// Default timer interval in minutes.
pub const DEFAULT_INTERVAL_MINS: u32 = 3;

/// Maximum batches per one-shot run (200 * 500 = 100,000 blocks).
const MAX_BATCHES: u32 = 200;

/// Status of the systemd user timer for a network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerState {
    NotInstalled,
    Inactive,
    Active,
}

impl TimerState {
    pub fn label(self) -> &'static str {
        match self {
            Self::NotInstalled => "not installed",
            Self::Inactive => "installed (inactive)",
            Self::Active => "active",
        }
    }
}

/// Format the desktop notification body for newly received outputs.
///
/// By default (`show_amount == false`), the exact XMR amount is omitted so
/// lock-screen notifications do not leak balances.
pub fn format_notification(new_outputs: u64, amount_pico: u64, show_amount: bool) -> String {
    if show_amount {
        let xmr = wallet::format_xmr_short(amount_pico);
        if new_outputs == 1 {
            format!("+{xmr} XMR received")
        } else {
            format!("+{xmr} XMR received ({new_outputs} outputs)")
        }
    } else if new_outputs == 1 {
        "Incoming XMR payment received".to_string()
    } else {
        format!("{new_outputs} incoming XMR payments received")
    }
}

/// Best-effort desktop notification without a terminal.
pub fn notify_desktop(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("notify-send")
            .args(["--app-name=xmrtui", title, body])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!("display notification {:?} with title {:?}", body, title);
        let _ = Command::new("osascript")
            .args(["-e", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(target_os = "windows")]
    {
        let script = windows_toast_script(title, body);
        let _ = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &script,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (title, body);
    }
}

/// Validate that `wallet` is watch-only. Spending wallets are strictly
/// rejected in unattended background mode.
pub fn require_watch_only(wallet: &wallet::OpenWallet) -> Result<(), String> {
    if !wallet.keys.is_view_only() {
        return Err(
            "watch-sync refuses a spending wallet — use a watch-only wallet file".to_string(),
        );
    }
    Ok(())
}

/// Read password from systemd `CREDENTIALS_DIRECTORY/password` if present,
/// falling back to `XMRTUI_PASSWORD_FILE` / `XMRTUI_PASSWORD`.
fn watch_password_from_env() -> Result<zeroize::Zeroizing<String>, String> {
    if let Ok(dir) = std::env::var("CREDENTIALS_DIRECTORY") {
        let cred = PathBuf::from(dir).join("password");
        if cred.is_file() {
            let raw = std::fs::read_to_string(&cred)
                .map_err(|e| format!("credential {}: {e}", cred.display()))?;
            let pass = raw.trim_end_matches(['\n', '\r']).to_string();
            if !pass.is_empty() {
                return Ok(zeroize::Zeroizing::new(pass));
            }
        }
    }
    password_from_env()
}

/// Run one watch-only sync pass: open, verify watch-only, scan, notify, exit.
pub async fn run_once() -> Result<String, String> {
    let path = wallet_path_from_env()?;
    let password = watch_password_from_env()?;
    let network = network_from_name(&std::env::var("XMRTUI_NETWORK").unwrap_or_default())?;
    let url = daemon_url_from_env();
    let show_amount = std::env::var("XMRTUI_NOTIFY_AMOUNT")
        .map(|v| matches!(v.trim(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false);

    let mut session = Session::open(&path, &password, network, &url).await?;
    require_watch_only(&session.wallet)?;

    let was_initial = session.wallet.start_at_tip || !session.wallet.start_hint.is_empty();
    let prev_outputs = session.wallet.outputs.len();

    let (new_outputs, synced) = session.sync(DEFAULT_BATCH, MAX_BATCHES).await?;
    if new_outputs > 0 && !was_initial {
        let received_pico: u64 = session
            .wallet
            .outputs
            .get(prev_outputs..)
            .unwrap_or(&[])
            .iter()
            .map(|o| o.amount)
            .sum();
        let body = format_notification(new_outputs, received_pico, show_amount);
        notify_desktop("xmrtui", &body);
        Ok(format!(
            "watch-sync: {body} (height {}/{})",
            session.wallet.scanned, session.tip
        ))
    } else {
        let state = if synced { "synced" } else { "partial" };
        Ok(format!(
            "watch-sync: {state} at {}/{} (no new payments)",
            session.wallet.scanned, session.tip
        ))
    }
}

/// If this process was started with `--watch-sync`, run one watch-only sync
/// pass and return the exit code. Returns `None` for a normal TUI start.
pub fn watch_entry() -> Option<i32> {
    let first = std::env::args_os().nth(1)?;
    if first != WATCH_FLAG {
        return None;
    }
    crate::cap_malloc_arenas();
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("watch-sync runtime: {e}");
            return Some(1);
        }
    };
    match rt.block_on(run_once()) {
        Ok(msg) => {
            println!("{msg}");
            Some(0)
        }
        Err(e) => {
            eprintln!("watch-sync: {e}");
            Some(1)
        }
    }
}

// --- systemd user timer/service management ----------------------------------

pub fn service_name(network: &str) -> String {
    format!("xmrtui-watch-{network}.service")
}

pub fn timer_name(network: &str) -> String {
    format!("xmrtui-watch-{network}.timer")
}

fn systemd_user_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("systemd").join("user");
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
        .join(".config")
        .join("systemd")
        .join("user")
}

pub fn service_unit_path(network: &str) -> PathBuf {
    systemd_user_dir().join(service_name(network))
}

pub fn timer_unit_path(network: &str) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        launchd_plist_path(network)
    }
    #[cfg(target_os = "windows")]
    {
        windows_cmd_path(network)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        systemd_user_dir().join(timer_name(network))
    }
}

fn home_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home);
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        if !profile.trim().is_empty() {
            return PathBuf::from(profile);
        }
    }
    PathBuf::from(".")
}

fn xmrtui_dir() -> PathBuf {
    home_dir().join(".xmrtui")
}

/// Auto-managed watch-only wallet file for `/watch enable`.
pub fn managed_wallet_path(network: &str) -> PathBuf {
    xmrtui_dir().join(format!("watch-{network}.xmrw"))
}

/// Auto-managed `0600` password file for `/watch enable`.
pub fn managed_password_path(network: &str) -> PathBuf {
    xmrtui_dir().join(format!("watch-{network}.pass"))
}

/// Create a separate watch-only wallet copy (view key only, never the spend
/// key) and a random `0600` password file so `/watch enable` works in one
/// step from an unlocked wallet.
pub fn provision_watch_wallet(
    source: &wallet::OpenWallet,
    network: &str,
) -> Result<(PathBuf, PathBuf), String> {
    let watch_keys = wallet::Keys::from_view_only_hex(&source.keys.view_hex())?;
    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    let pass = Zeroizing::new(hex::encode(raw));

    let wallet_path = managed_wallet_path(network);
    let pass_path = managed_password_path(network);
    if let Some(dir) = pass_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    }
    write_secret_file(&pass_path, pass.as_bytes())?;

    let mut watch_wallet = wallet::OpenWallet::new(watch_keys, source.network, source.scanned);
    watch_wallet.subaddress_lookahead = source.subaddress_lookahead;
    watch_wallet.subaddress_accounts = source.subaddress_accounts;
    watch_wallet.file = wallet_path.clone();
    watch_wallet.password = pass;
    wallet::save(&watch_wallet)?;

    Ok((wallet_path, pass_path))
}

fn write_secret_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    opts.open(path)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|e| format!("write {}: {e}", path.display()))
}

fn exec_arg(word: &str) -> String {
    let escaped = word
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    format!("\"{escaped}\"")
}

fn service_unit(
    network: &str,
    exe: &Path,
    wallet_path: &Path,
    password_file: &Path,
    daemon_url: &str,
    show_amount: bool,
) -> String {
    let amount_val = if show_amount { "1" } else { "0" };
    format!(
        "[Unit]\n\
Description=xmrtui watch-only background sync ({network})\n\
After=network-online.target\n\
Wants=network-online.target\n\
\n\
[Service]\n\
Type=oneshot\n\
Environment=XMRTUI_WALLET={}\n\
Environment=XMRTUI_PASSWORD_FILE={}\n\
Environment=XMRTUI_NETWORK={network}\n\
Environment=XMRTUI_DAEMON={}\n\
Environment=XMRTUI_NOTIFY_AMOUNT={amount_val}\n\
ExecStart={} {WATCH_FLAG}\n",
        exec_arg(&wallet_path.display().to_string()),
        exec_arg(&password_file.display().to_string()),
        exec_arg(daemon_url),
        exec_arg(&exe.display().to_string()),
    )
}

fn timer_unit(network: &str, interval_mins: u32) -> String {
    let mins = interval_mins.max(1);
    format!(
        "[Unit]\n\
Description=xmrtui watch-only background sync timer ({network})\n\
\n\
[Timer]\n\
OnBootSec=1min\n\
OnUnitActiveSec={mins}min\n\
Unit={}\n\
\n\
[Install]\n\
WantedBy=timers.target\n",
        service_name(network),
    )
}

fn systemctl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .map_err(|e| format!("systemctl --user {}: {e}", args.join(" ")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("systemctl --user {}: exited {}", args.join(" "), out.status)
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

// --- macOS launchd helpers --------------------------------------------------

#[allow(dead_code)]
pub fn launchd_label(network: &str) -> String {
    format!("io.xmrtui.watch.{network}")
}

#[allow(dead_code)]
pub fn launchd_plist_path(network: &str) -> PathBuf {
    home_dir()
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{}.plist", launchd_label(network)))
}

#[allow(dead_code)]
fn launchd_plist(
    network: &str,
    exe: &Path,
    wallet_path: &Path,
    password_file: &Path,
    daemon_url: &str,
    interval_mins: u32,
    show_amount: bool,
) -> String {
    let secs = interval_mins.max(1) * 60;
    let amount_val = if show_amount { "1" } else { "0" };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
  <key>Label</key>\n\
  <string>{}</string>\n\
  <key>ProgramArguments</key>\n\
  <array>\n\
    <string>{}</string>\n\
    <string>{WATCH_FLAG}</string>\n\
  </array>\n\
  <key>EnvironmentVariables</key>\n\
  <dict>\n\
    <key>XMRTUI_WALLET</key>\n\
    <string>{}</string>\n\
    <key>XMRTUI_PASSWORD_FILE</key>\n\
    <string>{}</string>\n\
    <key>XMRTUI_NETWORK</key>\n\
    <string>{}</string>\n\
    <key>XMRTUI_DAEMON</key>\n\
    <string>{}</string>\n\
    <key>XMRTUI_NOTIFY_AMOUNT</key>\n\
    <string>{amount_val}</string>\n\
  </dict>\n\
  <key>StartInterval</key>\n\
  <integer>{secs}</integer>\n\
  <key>RunAtLoad</key>\n\
  <true/>\n\
</dict>\n\
</plist>\n",
        xml_escape(&launchd_label(network)),
        xml_escape(&exe.display().to_string()),
        xml_escape(&wallet_path.display().to_string()),
        xml_escape(&password_file.display().to_string()),
        xml_escape(network),
        xml_escape(daemon_url),
    )
}

#[cfg(target_os = "macos")]
fn launchctl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("launchctl")
        .args(args)
        .output()
        .map_err(|e| format!("launchctl {}: {e}", args.join(" ")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("launchctl {}: exited {}", args.join(" "), out.status)
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

// --- Windows Task Scheduler & Toast helpers ---------------------------------

#[allow(dead_code)]
pub fn windows_task_name(network: &str) -> String {
    format!("xmrtui-watch-{network}")
}

#[allow(dead_code)]
pub fn windows_cmd_path(network: &str) -> PathBuf {
    xmrtui_dir().join(format!("watch-{network}.cmd"))
}

#[allow(dead_code)]
fn windows_cmd_script(
    network: &str,
    exe: &Path,
    wallet_path: &Path,
    password_file: &Path,
    daemon_url: &str,
    show_amount: bool,
) -> String {
    let amount_val = if show_amount { "1" } else { "0" };
    format!(
        "@echo off\r\n\
set \"XMRTUI_WALLET={}\"\r\n\
set \"XMRTUI_PASSWORD_FILE={}\"\r\n\
set \"XMRTUI_NETWORK={network}\"\r\n\
set \"XMRTUI_DAEMON={daemon_url}\"\r\n\
set \"XMRTUI_NOTIFY_AMOUNT={amount_val}\"\r\n\
\"{}\" {WATCH_FLAG}\r\n",
        wallet_path.display(),
        password_file.display(),
        exe.display(),
    )
}

#[allow(dead_code)]
fn windows_toast_script(title: &str, body: &str) -> String {
    let t = xml_escape(title).replace('\'', "''");
    let b = xml_escape(body).replace('\'', "''");
    format!(
        "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null; \
$xml = New-Object Windows.Data.Xml.Dom.XmlDocument; \
$xml.LoadXml('<toast><visual><binding template=\"ToastText02\"><text id=\"1\">{t}</text><text id=\"2\">{b}</text></binding></visual></toast>'); \
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml); \
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('xmrtui').Show($toast)"
    )
}

#[cfg(target_os = "windows")]
fn schtasks(args: &[&str]) -> Result<String, String> {
    let out = Command::new("schtasks")
        .args(args)
        .output()
        .map_err(|e| format!("schtasks {}: {e}", args.join(" ")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("schtasks {}: exited {}", args.join(" "), out.status)
        } else {
            err
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn cleanup_managed_files(network: &str) {
    let _ = std::fs::remove_file(managed_password_path(network));
    let managed_w = managed_wallet_path(network);
    let _ = std::fs::remove_file(&managed_w);
    let mut lock_name = managed_w.into_os_string();
    lock_name.push(".lock");
    let _ = std::fs::remove_file(PathBuf::from(lock_name));
}

/// Check whether the watch-only background timer is installed and active.
pub fn timer_status(network: &str) -> TimerState {
    #[cfg(target_os = "linux")]
    {
        if !timer_unit_path(network).is_file() {
            return TimerState::NotInstalled;
        }
        match systemctl(&["is-active", &timer_name(network)]) {
            Ok(s) if s == "active" => TimerState::Active,
            _ => TimerState::Inactive,
        }
    }
    #[cfg(target_os = "macos")]
    {
        if !launchd_plist_path(network).is_file() {
            return TimerState::NotInstalled;
        }
        match launchctl(&["list", &launchd_label(network)]) {
            Ok(_) => TimerState::Active,
            Err(_) => TimerState::Inactive,
        }
    }
    #[cfg(target_os = "windows")]
    {
        match schtasks(&["/Query", "/TN", &windows_task_name(network)]) {
            Ok(_) => TimerState::Active,
            Err(_) => TimerState::NotInstalled,
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = network;
        TimerState::NotInstalled
    }
}

/// Install, enable, and start the watch-only background timer
/// (systemd user timer on Linux, launchd agent on macOS, Task Scheduler on Windows).
pub fn install_timer(
    network: &str,
    wallet_path: &Path,
    password_file: &Path,
    daemon_url: &str,
    interval_mins: u32,
    show_amount: bool,
) -> Result<(PathBuf, PathBuf), String> {
    if !wallet_path.is_file() {
        return Err(format!("wallet file not found: {}", wallet_path.display()));
    }
    if !password_file.is_file() {
        return Err(format!(
            "password file not found: {}",
            password_file.display()
        ));
    }
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;

    #[cfg(target_os = "linux")]
    {
        let svc_path = service_unit_path(network);
        let tmr_path = timer_unit_path(network);
        if let Some(dir) = svc_path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        }
        std::fs::write(
            &svc_path,
            service_unit(
                network,
                &exe,
                wallet_path,
                password_file,
                daemon_url,
                show_amount,
            ),
        )
        .map_err(|e| format!("write {}: {e}", svc_path.display()))?;
        std::fs::write(&tmr_path, timer_unit(network, interval_mins))
            .map_err(|e| format!("write {}: {e}", tmr_path.display()))?;

        systemctl(&["daemon-reload"])?;
        systemctl(&["enable", "--now", &timer_name(network)])?;
        Ok((svc_path, tmr_path))
    }

    #[cfg(target_os = "macos")]
    {
        let plist_path = launchd_plist_path(network);
        if let Some(dir) = plist_path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        }
        let plist_str = plist_path.display().to_string();
        let _ = launchctl(&["unload", &plist_str]);
        std::fs::write(
            &plist_path,
            launchd_plist(
                network,
                &exe,
                wallet_path,
                password_file,
                daemon_url,
                interval_mins,
                show_amount,
            ),
        )
        .map_err(|e| format!("write {}: {e}", plist_path.display()))?;
        launchctl(&["load", "-w", &plist_str])?;
        Ok((plist_path.clone(), plist_path))
    }

    #[cfg(target_os = "windows")]
    {
        let cmd_path = windows_cmd_path(network);
        if let Some(dir) = cmd_path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        }
        std::fs::write(
            &cmd_path,
            windows_cmd_script(
                network,
                &exe,
                wallet_path,
                password_file,
                daemon_url,
                show_amount,
            ),
        )
        .map_err(|e| format!("write {}: {e}", cmd_path.display()))?;
        let mins = interval_mins.max(1).to_string();
        let task_name = windows_task_name(network);
        let tr = format!("\"{}\"", cmd_path.display());
        schtasks(&[
            "/Create", "/F", "/SC", "MINUTE", "/MO", &mins, "/TN", &task_name, "/TR", &tr,
        ])?;
        Ok((cmd_path.clone(), cmd_path))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (network, exe, daemon_url, interval_mins, show_amount);
        Err("background watch timer is not supported on this OS".to_string())
    }
}

/// Stop, disable, and delete the watch-only background timer and managed files.
pub fn remove_timer(network: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let svc_path = service_unit_path(network);
        let tmr_path = timer_unit_path(network);
        if !svc_path.is_file() && !tmr_path.is_file() {
            return Err(format!("{} is not installed", timer_name(network)));
        }
        let _ = systemctl(&["stop", &timer_name(network)]);
        let _ = systemctl(&["disable", &timer_name(network)]);
        let _ = systemctl(&["stop", &service_name(network)]);
        if tmr_path.is_file() {
            std::fs::remove_file(&tmr_path)
                .map_err(|e| format!("remove {}: {e}", tmr_path.display()))?;
        }
        if svc_path.is_file() {
            std::fs::remove_file(&svc_path)
                .map_err(|e| format!("remove {}: {e}", svc_path.display()))?;
        }
        let _ = systemctl(&["daemon-reload"]);
        cleanup_managed_files(network);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        let plist_path = launchd_plist_path(network);
        if !plist_path.is_file() {
            return Err(format!("{} is not installed", launchd_label(network)));
        }
        let plist_str = plist_path.display().to_string();
        let _ = launchctl(&["unload", "-w", &plist_str]);
        std::fs::remove_file(&plist_path)
            .map_err(|e| format!("remove {}: {e}", plist_path.display()))?;
        cleanup_managed_files(network);
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        let task_name = windows_task_name(network);
        let cmd_path = windows_cmd_path(network);
        let deleted = schtasks(&["/Delete", "/F", "/TN", &task_name]);
        if deleted.is_err() && !cmd_path.is_file() {
            return Err(format!("{task_name} is not installed"));
        }
        if cmd_path.is_file() {
            std::fs::remove_file(&cmd_path)
                .map_err(|e| format!("remove {}: {e}", cmd_path.display()))?;
        }
        cleanup_managed_files(network);
        Ok(())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = network;
        Err("background watch timer is not supported on this OS".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use monero_address::Network;

    #[test]
    fn refuses_spending_wallet() {
        let (keys, _) = wallet::Keys::generate_mnemonic();
        let w = wallet::OpenWallet::new(keys, Network::Mainnet, 0);
        let err = require_watch_only(&w).unwrap_err();
        assert!(err.contains("watch-only"), "unexpected error: {err}");
    }

    #[test]
    fn allows_watch_only_wallet() {
        let (keys, _) = wallet::Keys::generate_mnemonic();
        let watch_keys = wallet::Keys::from_view_only_hex(&keys.view_hex()).unwrap();
        let w = wallet::OpenWallet::new(watch_keys, Network::Mainnet, 0);
        assert!(require_watch_only(&w).is_ok());
    }

    #[test]
    fn notification_redacts_amount_by_default() {
        assert_eq!(
            format_notification(1, 250_000_000_000, false),
            "Incoming XMR payment received"
        );
        assert_eq!(
            format_notification(3, 250_000_000_000, false),
            "3 incoming XMR payments received"
        );
    }

    #[test]
    fn notification_shows_amount_when_opted_in() {
        let single = format_notification(1, 250_000_000_000, true);
        assert!(single.contains("0.25") && single.contains("XMR received"));
        let multi = format_notification(2, 250_000_000_000, true);
        assert!(multi.contains("0.25") && multi.contains("2 outputs"));
    }

    #[test]
    fn generates_valid_systemd_units() {
        let svc = service_unit(
            "mainnet",
            Path::new("/usr/local/bin/xmrtui"),
            Path::new("/home/user/.xmrtui/wallets/watch.xmrw"),
            Path::new("/home/user/.xmrtui/watch.pass"),
            "http://127.0.0.1:18081",
            false,
        );
        assert!(svc.contains("Type=oneshot"));
        assert!(svc.contains("ExecStart=\"/usr/local/bin/xmrtui\" --watch-sync"));
        assert!(svc.contains("XMRTUI_NOTIFY_AMOUNT=0"));

        let tmr = timer_unit("mainnet", 5);
        assert!(tmr.contains("OnUnitActiveSec=5min"));
        assert!(tmr.contains("Unit=xmrtui-watch-mainnet.service"));
    }

    #[test]
    fn provision_creates_watch_only_copy_without_spend_key() {
        let (keys, _) = wallet::Keys::generate_mnemonic();
        let mut src = wallet::OpenWallet::new(keys, Network::Stagenet, 12345);
        src.subaddress_lookahead = 50;
        let unique = format!("test-{}", std::process::id());
        let (w_path, p_path) = provision_watch_wallet(&src, &unique).unwrap();
        let pass = std::fs::read_to_string(&p_path).unwrap();
        let reopened = wallet::open_locked(&w_path, &pass, Some(Network::Stagenet)).unwrap();
        assert!(reopened.keys.is_view_only());
        assert_eq!(reopened.scanned, 12345);
        assert!(require_watch_only(&reopened).is_ok());
        drop(reopened);
        let _ = std::fs::remove_file(&p_path);
        let _ = std::fs::remove_file(&w_path);
        let mut lock = w_path.into_os_string();
        lock.push(".lock");
        let _ = std::fs::remove_file(PathBuf::from(lock));
    }

    #[test]
    fn generates_valid_macos_launchd_plist() {
        let plist = launchd_plist(
            "mainnet",
            Path::new("/usr/local/bin/xmrtui"),
            Path::new("/Users/alice/.xmrtui/watch-mainnet.xmrw"),
            Path::new("/Users/alice/.xmrtui/watch-mainnet.pass"),
            "http://127.0.0.1:18081",
            5,
            false,
        );
        assert!(plist.contains("<string>io.xmrtui.watch.mainnet</string>"));
        assert!(plist.contains("<string>--watch-sync</string>"));
        assert!(plist.contains("<integer>300</integer>"));
        assert!(plist.contains("<string>0</string>"));
    }

    #[test]
    fn generates_valid_windows_cmd_and_toast() {
        let cmd = windows_cmd_script(
            "mainnet",
            Path::new(r"C:\xmrtui\xmrtui.exe"),
            Path::new(r"C:\Users\alice\.xmrtui\watch-mainnet.xmrw"),
            Path::new(r"C:\Users\alice\.xmrtui\watch-mainnet.pass"),
            "http://127.0.0.1:18081",
            false,
        );
        assert!(cmd.contains("set \"XMRTUI_NOTIFY_AMOUNT=0\""));
        assert!(cmd.contains("\"C:\\xmrtui\\xmrtui.exe\" --watch-sync"));

        let toast = windows_toast_script("xmrtui", "Incoming XMR <payment> & 'test'");
        assert!(toast.contains("&lt;payment&gt; &amp; &apos;test&apos;"));
        assert!(toast.contains("ToastNotificationManager"));
    }
}
