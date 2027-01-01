use super::*;

/// `~/.xmrtui/exports`: where a bare `/export` puts the file. Not the
/// wallet directory — an export is a copy, and keeping it beside the
/// encrypted store invites treating it as a backup.
pub(super) fn exports_dir() -> std::path::PathBuf {
    xmrtui_core::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".xmrtui")
        .join("exports")
}

/// A path typed on the command line: strip one pair of surrounding
/// quotes (a path with spaces is usually pasted quoted) and expand a
/// leading `~/`, which no shell here would do.
pub(super) fn expand_path(raw: &str) -> std::path::PathBuf {
    let mut s = raw.trim();
    for q in ['"', '\''] {
        if s.len() >= 2 && s.starts_with(q) && s.ends_with(q) {
            s = &s[1..s.len() - 1];
            break;
        }
    }
    if s == "~" {
        return xmrtui_core::home_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
    }
    if let Some(rest) = s.strip_prefix("~/") {
        return xmrtui_core::home_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join(rest);
    }
    std::path::PathBuf::from(s)
}

/// `/export [path]`: the activity list as CSV, 0600. A bare `/export`
/// names the file after the wall-clock second so two exports never
/// collide, and an existing path is refused instead of overwritten — an
/// accounting export is evidence, not scratch space.
pub(super) fn export_csv_cmd(ctx: &Ctx, path: Option<String>) {
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    // Build the text under the wallet lock and write it outside: the
    // file system is not allowed to stall a scan.
    let csv = {
        let Ok(w) = wallet.try_lock() else {
            toast_err(ctx, "wallet busy scanning — try again");
            return;
        };
        wallet::export_csv(&w)
    };
    let path = match path {
        Some(p) => expand_path(&p),
        None => exports_dir().join(format!("history-{}.csv", unix_now())),
    };
    if let Some(dir) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            toast_err(ctx, format!("export: {}: {e}", dir.display()));
            return;
        }
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let written = opts
        .open(&path)
        .and_then(|mut f| f.write_all(csv.as_bytes()));
    match written {
        Ok(()) => toast(
            ctx,
            format!(
                "exported {} rows · {}",
                csv.lines().count().saturating_sub(1),
                path.display()
            ),
        ),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            toast_err(ctx, format!("export: {} already exists", path.display()))
        }
        Err(e) => toast_err(ctx, format!("export: {}: {e}", path.display())),
    }
}

/// `/backup [path]`: an explicit copy of the encrypted wallet file.
///
/// The file *is* the backup — keys, history and labels are all inside it,
/// sealed under the wallet password — so a backup is a byte-for-byte copy
/// made after a save. The copy is created fresh (`0600`) instead of
/// overwriting anything, and a bare `/backup` writes
/// `~/.xmrtui/exports/<name>-<unix>.xmrw`. Restoring is copying the file
/// back into `~/.xmrtui/wallets/` under a new name and opening it.
pub(super) fn backup_wallet_cmd(ctx: &Ctx, path: Option<String>) {
    match backup_wallet(ctx, path) {
        Ok(msg) => toast(ctx, msg),
        Err(e) => toast_err(ctx, e),
    }
}

/// The work behind `/backup`, split out so the keys card can show the
/// outcome inside the card instead of in the footer it covers.
pub(super) fn backup_wallet(ctx: &Ctx, path: Option<String>) -> Result<String, String> {
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        return Err("open a wallet first".to_string());
    };
    // The copy has to include the latest scan and history, so save first.
    let src = {
        let Ok(w) = wallet.try_lock() else {
            return Err("wallet busy scanning — try again".to_string());
        };
        if w.file.as_os_str().is_empty() {
            return Err("no wallet file set".to_string());
        }
        save(&w)?;
        w.file.clone()
    };
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "wallet".to_string());
    let dest = match path {
        Some(p) => expand_path(&p),
        None => exports_dir().join(format!("{stem}-{}.xmrw", unix_now())),
    };
    if dest == src {
        return Err("backup: that is the wallet file itself".to_string());
    }
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("backup: {}: {e}", dir.display()))?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let written = opts.open(&dest).and_then(|mut out| {
        let mut input = std::fs::File::open(&src)?;
        std::io::copy(&mut input, &mut out).map(|_| ())
    });
    match written {
        Ok(()) => Ok(format!(
            "backed up the encrypted wallet · {}",
            dest.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(format!("backup: {} already exists", dest.display()))
        }
        Err(e) => Err(format!("backup: {}: {e}", dest.display())),
    }
}

/// `/key-images export|import`: move the key images a watch-only wallet
/// cannot derive from the spending wallet. The file is encrypted under the
/// view key, so only a wallet with the same view key can read it.
pub(super) fn key_images_cmd(ctx: &Ctx, action: Option<String>, path: Option<String>) {
    match action.as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("export") => export_key_images_cmd(ctx, path),
        Some("import") => import_key_images_cmd(ctx, path),
        _ => toast_err(
            ctx,
            "usage: /key-images export [path] | /key-images import <path>",
        ),
    }
}

/// `/key-images export [path]`: the spending wallet's images, 0600, never
/// overwriting an existing path. A bare command writes
/// `~/.xmrtui/exports/key-images-<unix>.keyimages`.
pub(super) fn export_key_images_cmd(ctx: &Ctx, path: Option<String>) {
    let wallet = ctx
        .shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wallet
        .clone();
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    let (data, count) = {
        let Ok(w) = wallet.try_lock() else {
            toast_err(ctx, "wallet busy scanning — try again");
            return;
        };
        let count = w.outputs.len();
        match wallet::export_key_images(&w) {
            Ok(data) => (data, count),
            Err(e) => {
                toast_err(ctx, e);
                return;
            }
        }
    };
    let path = match path {
        Some(p) => expand_path(&p),
        None => exports_dir().join(format!("key-images-{}.keyimages", unix_now())),
    };
    if let Some(dir) = path.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            toast_err(ctx, format!("key images: {}: {e}", dir.display()));
            return;
        }
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    match opts.open(&path).and_then(|mut f| f.write_all(&data)) {
        Ok(()) => toast(
            ctx,
            format!("exported {count} key images · {}", path.display()),
        ),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => toast_err(
            ctx,
            format!("key images: {} already exists", path.display()),
        ),
        Err(e) => toast_err(ctx, format!("key images: {}: {e}", path.display())),
    }
}

/// `/key-images import <path>`: decrypt the file, ask the daemon which
/// images are spent, and apply the answer. The network call runs outside
/// the wallet lock so a scan batch is not held up by it.
pub(super) fn import_key_images_cmd(ctx: &Ctx, path: Option<String>) {
    let Some(raw) = path else {
        toast_err(ctx, "usage: /key-images import <path>");
        return;
    };
    let path = expand_path(&raw);
    let (wallet, daemon_url, connected) = {
        let sh = ctx.shared.lock().unwrap_or_else(|e| e.into_inner());
        (
            sh.wallet.clone(),
            sh.daemon_url.clone(),
            sh.daemon.is_some(),
        )
    };
    let Some(wallet) = wallet else {
        toast_err(ctx, "open a wallet first");
        return;
    };
    if !connected {
        toast_err(
            ctx,
            "connect a node first — importing key images asks which are spent",
        );
        return;
    }
    ctx.shared
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .say(Severity::Info, "importing key images…");
    let shared = ctx.shared.clone();
    ctx.rt.spawn(async move {
        let result = async {
            let data =
                std::fs::read(&path).map_err(|e| format!("key images: {}: {e}", path.display()))?;
            let records = {
                let w = wallet.lock().await;
                wallet::decode_key_images(&w, &data)?
            };
            let status = wallet::fetch_key_images_status(&daemon_url, &records).await?;
            let mut w = wallet.lock().await;
            let report = wallet::apply_key_images(&mut w, &records, &status)?;
            let save_error = wallet::save(&w).err();
            let mut msg = format!(
                "key images: {} matched ({} spent, {} unspent, {} XMR)",
                report.matched,
                report.spent,
                report.unspent,
                wallet::format_xmr_short(report.unspent_amount)
            );
            if report.unmatched > 0 {
                msg.push_str(&format!(", {} not in this wallet", report.unmatched));
            }
            if let Some(e) = save_error {
                return Err(format!("{msg}, but the wallet was not saved: {e}"));
            }
            Ok::<String, String>(msg)
        }
        .await;
        let mut sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        match result {
            Ok(msg) => sh.say(Severity::Ok, msg),
            Err(e) => sh.say(Severity::Err, e),
        }
    });
}
