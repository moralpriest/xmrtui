//! Watch-only background sync and desktop payment notifications.
//!
//! Runs as a one-shot CLI mode (`xmrtui --watch-sync`) driven by a systemd
//! user timer on Linux, a launchd agent on macOS, or Task Scheduler on
//! Windows. By design it **refuses spending wallets**: only a watch-only
//! wallet (private view key + public spend key) is allowed, so an unattended
//! background job can never touch or expose spend keys.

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

#[cfg(any(target_os = "linux", test))]
fn linux_notify_args<'a>(title: &'a str, body: &'a str) -> [&'a str; 4] {
    ["--app-name=xmrtui", "--", title, body]
}

#[cfg(any(target_os = "macos", test))]
fn macos_osascript_args<'a>(title: &'a str, body: &'a str) -> [&'a str; 9] {
    [
        "-e",
        "on run argv",
        "-e",
        "display notification (item 1 of argv) with title (item 2 of argv)",
        "-e",
        "end run",
        "--",
        body,
        title,
    ]
}

/// Best-effort desktop notification without a terminal.
pub fn notify_desktop(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("notify-send")
            .args(linux_notify_args(title, body))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("osascript")
            .args(macos_osascript_args(title, body))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("powershell.exe")
            .env("XMRTUI_TOAST_TITLE", title)
            .env("XMRTUI_TOAST_BODY", body)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                windows_toast_script(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    // Termux: needs the `termux-api` package and app; without them the
    // spawn fails and the notification is skipped.
    #[cfg(target_os = "android")]
    {
        let _ = Command::new("termux-notification")
            .args(["--title", title, "--content", body])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows",
        target_os = "android"
    )))]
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
fn watch_password_from_env() -> Result<Zeroizing<String>, String> {
    if let Ok(dir) = std::env::var("CREDENTIALS_DIRECTORY") {
        let cred = PathBuf::from(dir).join("password");
        if cred.is_file() {
            let mut raw = Zeroizing::new(
                std::fs::read_to_string(&cred)
                    .map_err(|e| format!("credential {}: {e}", cred.display()))?,
            );
            while raw.ends_with(['\n', '\r']) {
                raw.pop();
            }
            if !raw.is_empty() {
                return Ok(raw);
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

fn xmrtui_dir() -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xmrtui")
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
    let mut raw = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(raw.as_mut());
    let pass = Zeroizing::new(hex::encode(raw.as_slice()));

    let wallet_path = managed_wallet_path(network);
    let pass_path = managed_password_path(network);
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
    crate::write_atomic(path, bytes, true).map_err(|e| format!("write {}: {e}", path.display()))
}

#[cfg(any(target_os = "linux", test))]
fn service_unit(
    network: &str,
    exe: &Path,
    wallet_path: &Path,
    password_file: &Path,
    daemon_url: &str,
    show_amount: bool,
) -> Result<String, String> {
    let network = validate_network(network)?;
    let amount_val = if show_amount { "1" } else { "0" };
    Ok(format!(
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
        exec_arg(&wallet_path.display().to_string())?,
        exec_arg(&password_file.display().to_string())?,
        exec_arg(daemon_url)?,
        exec_arg(&exe.display().to_string())?,
    ))
}

#[cfg(any(target_os = "linux", test))]
fn timer_unit(network: &str, interval_mins: u32) -> Result<String, String> {
    let network = validate_network(network)?;
    let mins = interval_mins.max(1);
    Ok(format!(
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
    ))
}

#[cfg(any(target_os = "linux", test))]
use crate::os_unit::exec_arg;
#[cfg(target_os = "macos")]
use crate::os_unit::launchctl;
#[cfg(target_os = "windows")]
use crate::os_unit::schtasks;
#[cfg(target_os = "linux")]
use crate::os_unit::systemctl;
use crate::os_unit::{
    reject_control_chars, systemd_user_dir, validate_cmd_arg, validate_network, xml_escape,
};

// --- macOS launchd helpers --------------------------------------------------

#[allow(dead_code)]
pub fn launchd_label(network: &str) -> String {
    format!("io.xmrtui.watch.{network}")
}

#[allow(dead_code)]
pub fn launchd_plist_path(network: &str) -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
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
) -> Result<String, String> {
    let network = validate_network(network)?;
    let exe_s = exe.display().to_string();
    let wallet_s = wallet_path.display().to_string();
    let pass_s = password_file.display().to_string();
    reject_control_chars("executable path", &exe_s)?;
    reject_control_chars("wallet path", &wallet_s)?;
    reject_control_chars("password file path", &pass_s)?;
    reject_control_chars("daemon URL", daemon_url)?;
    let secs = interval_mins.max(1) * 60;
    let amount_val = if show_amount { "1" } else { "0" };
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
        xml_escape(&exe_s),
        xml_escape(&wallet_s),
        xml_escape(&pass_s),
        xml_escape(network),
        xml_escape(daemon_url),
    ))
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
) -> Result<String, String> {
    let network = validate_network(network)?;
    let exe_s = exe.display().to_string();
    let wallet_s = wallet_path.display().to_string();
    let pass_s = password_file.display().to_string();
    validate_cmd_arg("executable path", &exe_s)?;
    validate_cmd_arg("wallet path", &wallet_s)?;
    validate_cmd_arg("password file path", &pass_s)?;
    validate_cmd_arg("daemon URL", daemon_url)?;
    let amount_val = if show_amount { "1" } else { "0" };
    Ok(format!(
        "@echo off\r\n\
set \"XMRTUI_WALLET={wallet_s}\"\r\n\
set \"XMRTUI_PASSWORD_FILE={pass_s}\"\r\n\
set \"XMRTUI_NETWORK={network}\"\r\n\
set \"XMRTUI_DAEMON={daemon_url}\"\r\n\
set \"XMRTUI_NOTIFY_AMOUNT={amount_val}\"\r\n\
\"{exe_s}\" {WATCH_FLAG}\r\n",
    ))
}

#[allow(dead_code)]
fn windows_toast_script() -> &'static str {
    "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null; \
$xml = New-Object Windows.Data.Xml.Dom.XmlDocument; \
$xml.LoadXml('<toast><visual><binding template=\"ToastText02\"><text id=\"1\"></text><text id=\"2\"></text></binding></visual></toast>'); \
$nodes = $xml.GetElementsByTagName('text'); \
$nodes.Item(0).AppendChild($xml.CreateTextNode($env:XMRTUI_TOAST_TITLE)) | Out-Null; \
$nodes.Item(1).AppendChild($xml.CreateTextNode($env:XMRTUI_TOAST_BODY)) | Out-Null; \
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml); \
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('xmrtui').Show($toast)"
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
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

#[cfg(any(target_os = "linux", test))]
#[allow(clippy::too_many_arguments)]
fn write_systemd_timer_units(
    svc_path: &Path,
    tmr_path: &Path,
    network: &str,
    exe: &Path,
    wallet_path: &Path,
    password_file: &Path,
    daemon_url: &str,
    interval_mins: u32,
    show_amount: bool,
) -> Result<(), String> {
    let clean_url = crate::node_auth::adopt(daemon_url);
    let svc_content = service_unit(
        network,
        exe,
        wallet_path,
        password_file,
        &clean_url,
        show_amount,
    )?;
    let tmr_content = timer_unit(network, interval_mins)?;
    crate::write_atomic(svc_path, svc_content.as_bytes(), true)
        .map_err(|e| format!("write {}: {e}", svc_path.display()))?;
    crate::write_atomic(tmr_path, tmr_content.as_bytes(), true)
        .map_err(|e| format!("write {}: {e}", tmr_path.display()))?;
    Ok(())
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
    let network = validate_network(network)?;
    let daemon_url = crate::node_auth::adopt(daemon_url);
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
        write_systemd_timer_units(
            &svc_path,
            &tmr_path,
            network,
            &exe,
            wallet_path,
            password_file,
            &daemon_url,
            interval_mins,
            show_amount,
        )?;

        systemctl(&["daemon-reload"])?;
        systemctl(&["enable", "--now", &timer_name(network)])?;
        Ok((svc_path, tmr_path))
    }

    #[cfg(target_os = "macos")]
    {
        let plist_path = launchd_plist_path(network);
        let plist_str = plist_path.display().to_string();
        let _ = launchctl(&["unload", &plist_str]);
        let content = launchd_plist(
            network,
            &exe,
            wallet_path,
            password_file,
            &daemon_url,
            interval_mins,
            show_amount,
        )?;
        crate::write_atomic(&plist_path, content.as_bytes(), true)
            .map_err(|e| format!("write {}: {e}", plist_path.display()))?;
        launchctl(&["load", "-w", &plist_str])?;
        Ok((plist_path.clone(), plist_path))
    }

    #[cfg(target_os = "windows")]
    {
        let cmd_path = windows_cmd_path(network);
        let content = windows_cmd_script(
            network,
            &exe,
            wallet_path,
            password_file,
            &daemon_url,
            show_amount,
        )?;
        crate::write_atomic(&cmd_path, content.as_bytes(), true)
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
    let network = validate_network(network)?;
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
        )
        .unwrap();
        assert!(svc.contains("Type=oneshot"));
        assert!(svc.contains("ExecStart=\"/usr/local/bin/xmrtui\" --watch-sync"));
        assert!(svc.contains("XMRTUI_NOTIFY_AMOUNT=0"));

        let tmr = timer_unit("mainnet", 5).unwrap();
        assert!(tmr.contains("OnUnitActiveSec=5min"));
        assert!(tmr.contains("Unit=xmrtui-watch-mainnet.service"));
    }

    #[test]
    fn unit_and_script_generators_reject_injection_inputs() {
        assert!(service_unit(
            "mainnet\nExecStart=/bin/sh",
            Path::new("/usr/local/bin/xmrtui"),
            Path::new("/tmp/w"),
            Path::new("/tmp/p"),
            "http://127.0.0.1:18081",
            false,
        )
        .is_err());
        assert!(service_unit(
            "mainnet",
            Path::new("/usr/local/bin/xmrtui"),
            Path::new("/tmp/w"),
            Path::new("/tmp/p"),
            "http://127.0.0.1:18081\nExecStart=/bin/evil",
            false,
        )
        .is_err());
        assert!(timer_unit("evilnet", 5).is_err());
        assert!(launchd_plist(
            "evilnet",
            Path::new("/usr/local/bin/xmrtui"),
            Path::new("/tmp/w"),
            Path::new("/tmp/p"),
            "http://127.0.0.1:18081",
            5,
            false,
        )
        .is_err());
        assert!(launchd_plist(
            "mainnet",
            Path::new("/usr/local/bin/xmrtui"),
            Path::new("/tmp/w"),
            Path::new("/tmp/p"),
            "http://127.0.0.1:18081\nfoo",
            5,
            false,
        )
        .is_err());
        for bad_url in [
            "http://127.0.0.1:18081&calc.exe",
            "http://127.0.0.1:18081|calc",
            "http://127.0.0.1:18081%TEMP%",
            "http://127.0.0.1:18081\"&calc",
            "http://127.0.0.1:18081^&calc",
        ] {
            assert!(
                windows_cmd_script(
                    "mainnet",
                    Path::new(r"C:\xmrtui\xmrtui.exe"),
                    Path::new(r"C:\w"),
                    Path::new(r"C:\p"),
                    bad_url,
                    false,
                )
                .is_err(),
                "expected cmd injection rejection for {bad_url:?}"
            );
        }
    }

    #[test]
    fn desktop_notification_builders_prevent_argument_and_script_injection() {
        let linux = linux_notify_args("-u", "--expire-time=0");
        assert_eq!(linux[0], "--app-name=xmrtui");
        assert_eq!(linux[1], "--");
        assert_eq!(linux[2], "-u");
        assert_eq!(linux[3], "--expire-time=0");

        let mac = macos_osascript_args("title \"quoted\"", "body $(id)");
        assert_eq!(mac[0], "-e");
        assert_eq!(mac[1], "on run argv");
        assert_eq!(mac[6], "--");
        assert_eq!(mac[7], "body $(id)");
        assert_eq!(mac[8], "title \"quoted\"");

        let win = windows_toast_script();
        assert!(win.contains("$env:XMRTUI_TOAST_TITLE"));
        assert!(win.contains("$env:XMRTUI_TOAST_BODY"));
        assert!(win.contains("CreateTextNode"));
    }

    #[test]
    fn timer_units_strip_daemon_credentials_and_set_0600() {
        let dir = std::env::temp_dir().join(format!("xmrtui-watch-cred-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let svc = dir.join("xmrtui-watch-mainnet.service");
        let tmr = dir.join("xmrtui-watch-mainnet.timer");
        write_systemd_timer_units(
            &svc,
            &tmr,
            "mainnet",
            Path::new("/usr/local/bin/xmrtui"),
            Path::new("/tmp/watch.xmrw"),
            Path::new("/tmp/watch.pass"),
            "http://alice:supersecret@127.0.0.1:18081",
            3,
            false,
        )
        .unwrap();
        let svc_text = std::fs::read_to_string(&svc).unwrap();
        assert!(!svc_text.contains("supersecret"), "{svc_text}");
        assert!(!svc_text.contains("alice:"), "{svc_text}");
        assert!(svc_text.contains("http://127.0.0.1:18081"), "{svc_text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&svc).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                std::fs::metadata(&tmr).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn provision_creates_watch_only_copy_without_spend_key() {
        let (keys, _) = wallet::Keys::generate_mnemonic();
        let mut src = wallet::OpenWallet::new(keys, Network::Stagenet, 12345);
        src.subaddress_lookahead = 50;
        let unique = format!("test-{}", std::process::id());
        let (w_path, p_path) = provision_watch_wallet(&src, &unique).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&p_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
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
        )
        .unwrap();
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
        )
        .unwrap();
        assert!(cmd.contains("set \"XMRTUI_NOTIFY_AMOUNT=0\""));
        assert!(cmd.contains("\"C:\\xmrtui\\xmrtui.exe\" --watch-sync"));

        let toast = windows_toast_script();
        assert!(toast.contains("$env:XMRTUI_TOAST_TITLE"));
        assert!(toast.contains("$env:XMRTUI_TOAST_BODY"));
        assert!(toast.contains("ToastNotificationManager"));
    }
}
