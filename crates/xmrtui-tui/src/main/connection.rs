use super::*;

pub(super) async fn connect_daemon_inner(
    shared: Arc<Mutex<Shared>>,
    url: String,
    network: String,
    stop: Arc<Stop>,
) {
    {
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        // This is the connection the rest of the app measures against;
        // catch-up switches here too, not just in `connect_daemon`.
        sh.daemon_url = url.clone();
        sh.daemon_net = network.to_lowercase();
        sh.daemon_status = daemon::ConnStatus::Connecting;
        sh.daemon_error.clear();
    }
    let dial = match tokio::time::timeout(TIP_WAIT, tor::dial(&url)).await {
        Ok(Ok(dial)) => dial,
        Ok(Err(e)) => {
            let mut sh = lock_shared(&shared);
            sh.daemon_status = daemon::ConnStatus::Failed;
            sh.daemon_error = short_error(&e);
            sh.say(Severity::Err, format!("local rpc: {e}"));
            return;
        }
        Err(_) => {
            let mut sh = lock_shared(&shared);
            sh.daemon_status = daemon::ConnStatus::Failed;
            sh.daemon_error = "timed out".to_string();
            sh.say(Severity::Err, "local rpc: timed out");
            return;
        }
    };
    match tokio::time::timeout(TIP_WAIT, SimpleRequestTransport::new(dial.clone())).await {
        Ok(Ok(daemon)) => {
            use monero_wallet::interface::ProvidesBlockchainMeta;
            match tokio::time::timeout(TIP_WAIT, daemon.latest_block_number()).await {
                Ok(Ok(tip)) => {
                    let gen = {
                        let mut sh = lock_shared(&shared);
                        sh.daemon = Some(daemon.clone());
                        sh.set_tip(tip as u64);
                        sh.daemon_status = daemon::ConnStatus::Ready;
                        sh.daemon_error.clear();
                        sh.say(Severity::Ok, format!("local node up, tip {tip}"));
                        sh.bump_gen()
                    };
                    // The local node is now this network's previous node:
                    // the next unlock restores it, not the remote it
                    // replaced. `network` arrives capitalised from the
                    // picker, and `node` rows are keyed lowercase.
                    save_node(&network.to_ascii_lowercase(), &url);
                    resolve_restore_hint(&shared, &url, tip as u64).await;
                    let lanes = FetchLanes::connect(&dial, daemon, FETCH_LANES - 1).await;
                    spawn_scan(&shared, lanes, &url, gen, &stop);
                    tokio::spawn(tip_heartbeat(shared.clone(), gen, stop.clone()));
                }
                Ok(Err(e)) => {
                    let mut sh = lock_shared(&shared);
                    sh.daemon_status = daemon::ConnStatus::Failed;
                    sh.daemon_error = short_error(&e.to_string());
                    sh.say(Severity::Err, format!("local tip: {e}"));
                }
                Err(_) => {
                    let mut sh = lock_shared(&shared);
                    sh.daemon_status = daemon::ConnStatus::Failed;
                    sh.daemon_error = "timed out".to_string();
                    sh.say(Severity::Err, "local tip: timed out");
                }
            }
        }
        Ok(Err(e)) => {
            let mut sh = lock_shared(&shared);
            sh.daemon_status = daemon::ConnStatus::Failed;
            sh.daemon_error = short_error(&e.to_string());
            sh.say(Severity::Err, format!("local rpc: {e}"));
        }
        Err(_) => {
            let mut sh = lock_shared(&shared);
            sh.daemon_status = daemon::ConnStatus::Failed;
            sh.daemon_error = "timed out".to_string();
            sh.say(Severity::Err, "local rpc: timed out");
        }
    }
}

// --- receive copy ---------------------------------------------------------

/// Clipboard readers, first hit wins. `wl-paste` comes first because a
/// Wayland session often still exports a DISPLAY that points at XWayland,
/// where `xclip` would read a different (stale) clipboard.
pub(super) const CLIPBOARD_CMDS: &[(&str, &[&str])] = &[
    ("wl-paste", &["--no-newline"]),
    ("xclip", &["-o", "-selection", "clipboard"]),
    ("xsel", &["-b"]),
    ("pbpaste", &[]),
    ("termux-clipboard-get", &[]),
];

/// `ctrl+v`: read the clipboard ourselves instead of waiting for a paste
/// event that the terminal or multiplexer may never send.
pub(super) fn paste_clipboard(ctx: &Ctx, app: &mut App) {
    if app.pending_backup.is_some() {
        return;
    }
    for (cmd, args) in CLIPBOARD_CMDS {
        let Ok(out) = std::process::Command::new(cmd).args(*args).output() else {
            continue; // not installed on this machine
        };
        if !out.status.success() {
            continue;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        if text.trim().is_empty() {
            continue;
        }
        app.insert_text(&text);
        return;
    }
    toast_err(
        ctx,
        "clipboard empty or no reader — use your terminal's paste",
    );
}
