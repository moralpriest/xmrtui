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
//!
//! The same child can also run as a background user service (see
//! [`install_service`]) under systemd on Linux, launchd on macOS, or Task
//! Scheduler on Windows: that node outlives the TUI and starts at login, and
//! the child code is unchanged because the service runs this binary with
//! [`CHILD_FLAG`].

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

/// `$XDG_*` if set, else the usual dotdir under the user's home directory.
fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => crate::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(fallback),
    }
}

/// The user-editable node settings. One file for every network: the network
/// and data directories are applied in `run_child` at launch, so switching
/// networks never rewrites anything the user edited.
pub fn config_path() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
        .join("xmrtui")
        .join("cuprate.toml")
}

/// Official MRL spy-node ban list (Boog900/monero-ban-list, includes Spruce Creek AS).
pub const BAN_LIST_URL: &str =
    "https://raw.githubusercontent.com/Boog900/monero-ban-list/refs/heads/main/ban_list.txt";

/// Bundled snapshot of the MRL spy-node ban list so the first launch is
/// protected even offline.
const BUNDLED_BAN_LIST: &str = include_str!("ban_list.txt");

/// Where the local Cuprate node's static IP/CIDR ban list lives.
pub fn ban_list_path() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
        .join("xmrtui")
        .join("ban_list.txt")
}

/// Ensure `~/.config/xmrtui/ban_list.txt` exists, seeding it with the bundled
/// MRL spy-node ban list (including Spruce Creek subnets) on first run.
pub fn write_ban_list_if_missing() -> Result<PathBuf, String> {
    let path = ban_list_path();
    if path.exists() {
        return Ok(path);
    }
    crate::write_atomic(&path, BUNDLED_BAN_LIST.as_bytes(), false)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(path)
}

/// Count valid IP/CIDR rules in a `monerod`-format `ban_list.txt`.
pub fn count_ban_entries(text: &str) -> usize {
    text.lines()
        .filter_map(|raw| {
            let line = raw.split('#').next()?.trim();
            if line.is_empty() {
                return None;
            }
            if let Some((ip, prefix)) = line.split_once('/') {
                let p = prefix.trim().parse::<u32>().ok()?;
                match ip.trim().parse::<std::net::IpAddr>().ok()? {
                    std::net::IpAddr::V4(_) if p <= 32 => Some(()),
                    std::net::IpAddr::V6(_) if p <= 128 => Some(()),
                    _ => None,
                }
            } else {
                line.parse::<std::net::IpAddr>().ok().map(|_| ())
            }
        })
        .count()
}

/// Number of active rules in the local ban list file (falling back to the
/// bundled list count before first write).
pub fn ban_list_count() -> usize {
    match std::fs::read_to_string(ban_list_path()) {
        Ok(text) => count_ban_entries(&text),
        Err(_) => count_ban_entries(BUNDLED_BAN_LIST),
    }
}

/// Download the latest MRL ban list from [`BAN_LIST_URL`] and write it to
/// [`ban_list_path`]. Restart the local node to apply the updated list.
pub async fn refresh_ban_list() -> Result<usize, String> {
    let client = crate::tor::proxy_builder_result(crate::tor::client_builder())?
        .build()
        .map_err(|e| format!("ban list client: {e}"))?;
    let resp = client
        .get(BAN_LIST_URL)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("fetch ban list: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("fetch ban list: HTTP {}", resp.status()));
    }
    let body = crate::read_text_limited(resp, crate::MAX_HTTP_BODY_JSON)
        .await
        .map_err(|e| format!("read ban list: {e}"))?;
    let count = count_ban_entries(&body);
    if count == 0 {
        return Err("downloaded ban list contained no valid IP/CIDR entries".to_string());
    }
    let path = ban_list_path();
    crate::write_atomic(&path, body.as_bytes(), false)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(count)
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
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xmrtui")
        .join("cuprate")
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

/// Every setting cuprated understands, with its documentation, written once.
///
/// Writing the full file rather than a hand-picked handful is the point: an
/// option nobody surfaced in this UI is still one line in a documented file,
/// and the `/local` cards edit those same lines in place.
fn write_config_if_missing() -> Result<PathBuf, String> {
    let path = config_path();
    if path.exists() {
        upgrade_legacy_config(&path)?;
        return Ok(path);
    }
    // cuprated generates its own documented config; the two values xmrtui
    // overrides at launch get a note here so editing them is not a mystery.
    let toml = format!("{}{}", config_header(), Config::documented_config());
    crate::write_atomic(&path, toml.as_bytes(), false)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(path)
}

fn config_header() -> &'static str {
    "# Cuprate node settings for xmrtui.\n\
# The network and the data directories are set by xmrtui at launch, so\n\
# those lines here are ignored; every other option below is read as written.\n\
# Stop and start the node (`x`, then `enter` on /local) to apply a change.\n\n"
}

/// The first config xmrtui wrote was four lines; cuprated's own documents
/// every option. A file that carries xmrtui's header is ours to upgrade, so
/// its values are carried into the full config once. A file a person wrote is
/// never touched — it has no header, and it may be exactly what they want.
fn upgrade_legacy_config(path: &Path) -> Result<(), String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(());
    };
    let ours = text.starts_with("# Cuprate node settings for xmrtui");
    // cuprated's documented file starts with its own ASCII header.
    if !ours || text.contains("##     ____") {
        return Ok(());
    }
    let Ok(old) = text.parse::<toml_edit::DocumentMut>() else {
        return Ok(());
    };
    let documented = Config::documented_config();
    let mut doc = documented
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| format!("cuprated documented config: {e}"))?;
    let mut leaves = Vec::new();
    walk(old.as_table(), "", &mut leaves);
    for setting in leaves {
        if let Ok(value) = value_item(&setting.value) {
            // A key cuprated no longer has is dropped rather than added: the
            // file must parse, and an unknown key is a hard error for it.
            let _ = put(&mut doc, &setting.key, value);
        }
    }
    let toml = format!("{}{doc}", config_header());
    crate::write_atomic(path, toml.as_bytes(), false)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(())
}

/// Parse one typed value (`true`, `18081`, `"host"`) into a TOML item.
fn value_item(raw: &str) -> Result<toml_edit::Item, String> {
    let probe = format!("v = {}", raw.trim());
    let parsed = probe
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| format!("not a toml value: {e}"))?;
    Ok(parsed["v"].clone())
}

/// Set a dotted key, creating the tables it needs.
fn put(doc: &mut toml_edit::DocumentMut, key: &str, value: toml_edit::Item) -> Result<(), String> {
    let parts: Vec<&str> = key.split('.').collect();
    let mut table = doc.as_table_mut();
    for part in &parts[..parts.len().saturating_sub(1)] {
        let entry = table
            .entry(part)
            .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()));
        table = entry
            .as_table_mut()
            .ok_or_else(|| format!("{part} is not a table"))?;
    }
    if let Some(last) = parts.last() {
        table[last] = value;
    }
    Ok(())
}

/// One editable line of the config file, as a dotted key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    pub key: String,
    pub value: String,
}

/// Read the config file, keeping its text so an edit writes back only the one
/// value and leaves the documentation around it alone.
fn read_doc() -> Result<toml_edit::DocumentMut, String> {
    read_doc_at(&config_path())
}

fn read_doc_at(path: &Path) -> Result<toml_edit::DocumentMut, String> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.parse::<toml_edit::DocumentMut>()
        .map_err(|e| format!("parse {}: {e}", path.display()))
}

/// Every leaf setting in the file. `network` and `fs.*` are left out because
/// xmrtui sets them from the open wallet at launch, so editing them here would
/// be a line that can never take effect.
fn is_overridden(key: &str) -> bool {
    key == "network" || key == "fs" || key.starts_with("fs.")
}

fn walk(table: &dyn toml_edit::TableLike, prefix: &str, out: &mut Vec<Setting>) {
    for (name, item) in table.iter() {
        let key = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}.{name}")
        };
        if is_overridden(&key) {
            continue;
        }
        if let Some(value) = item.as_value() {
            out.push(Setting {
                key,
                value: value.to_string().trim().to_string(),
            });
        } else if let Some(child) = item.as_table_like() {
            walk(child, &key, out);
        }
    }
}

/// The settings the `/local` options card lists, in file order.
///
/// The file is created here if it has never been written: configuring a node
/// before its first start is the point of the card, and an empty list would
/// make the first launch the only one you cannot configure.
pub fn settings() -> Result<Vec<Setting>, String> {
    let path = write_config_if_missing()?;
    settings_at(&path)
}

fn settings_at(path: &Path) -> Result<Vec<Setting>, String> {
    let doc = read_doc_at(path)?;
    let mut out = Vec::new();
    walk(doc.as_table(), "", &mut out);
    Ok(out)
}

/// Write one setting back into the config file.
///
/// The typed text is parsed as a TOML value, so `true`, `18081`, `"0.0.0.0"`
/// and `{ secs = 30, nanos = 0 }` all work; a bare word that is not a value is
/// refused instead of being stored as a string the node would reject.
pub fn set_setting(key: &str, raw: &str) -> Result<(), String> {
    set_setting_at(&config_path(), key, raw)
}

fn set_setting_at(path: &Path, key: &str, raw: &str) -> Result<(), String> {
    if is_overridden(key) {
        return Err(format!("{key} is set by xmrtui from the open wallet"));
    }
    let value = value_item(raw)?;
    let mut doc = read_doc_at(path)?;
    put(&mut doc, key, value)?;
    // Inspect the resulting document after applying any edit (including
    // inline tables like `rpc.unrestricted = { address = "0.0.0.0" }`).
    if let Some(addr_item) = lookup(&doc, &["rpc", "unrestricted", "address"]) {
        match addr_item.as_value().and_then(|v| v.as_str()) {
            Some(host) if crate::tor::is_loopback_host(host) => {}
            Some(host) => {
                return Err(format!(
                    "refusing to bind unrestricted RPC to non-loopback address {host:?}; use 127.0.0.1 or ::1"
                ));
            }
            None => {
                return Err(
                    "rpc.unrestricted.address must be a loopback address string (127.0.0.1 or ::1)"
                        .to_string(),
                );
            }
        }
    }
    crate::write_atomic(path, doc.to_string().as_bytes(), false)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(())
}

/// Whether a chain for `network` has already been started on this machine.
///
/// Cuprate keeps mainnet at the data root and the other networks in a
/// subdirectory of it, with its database in `fjall`. A config or a cache
/// left by a launch that never synced has no `fjall`, so this separates
/// "local has been used here" from "local was almost started" — which is
/// what makes a later unlock prefer it without a preference file.
pub fn has_chain(network: &str) -> bool {
    has_chain_at(&data_root(), network)
}

fn has_chain_at(root: &Path, network: &str) -> bool {
    let dir = match network.to_ascii_lowercase().as_str() {
        "mainnet" | "" => root.to_path_buf(),
        other => root.join(other),
    };
    dir.join("fjall").is_dir()
}

/// The unrestricted RPC URL the config file describes, per network.
///
/// The parent needs the same address the child will bind to; reading it from
/// the file keeps a custom port from looking like a node that never came up.
pub fn rpc_url(network: &str) -> String {
    url_from_doc(read_doc().ok().as_ref(), network)
}

fn url_from_doc(doc: Option<&toml_edit::DocumentMut>, network: &str) -> String {
    let raw_host = doc
        .as_ref()
        .and_then(|doc| lookup(doc, &["rpc", "unrestricted", "address"]))
        .and_then(|item| item.as_value())
        .and_then(|v| v.as_str())
        .unwrap_or("127.0.0.1");
    // Normalize wildcard bind addresses to loopback for the local client URL
    // and bracket IPv6 literals.
    let host = match raw_host.trim() {
        "0.0.0.0" => "127.0.0.1".to_string(),
        "::" | "[::]" | "::1" | "[::1]" => "[::1]".to_string(),
        other if other.contains(':') && !other.starts_with('[') => format!("[{other}]"),
        other => other.to_string(),
    };
    let custom = doc
        .as_ref()
        .and_then(|doc| lookup(doc, &["rpc", "unrestricted", "port"]))
        .and_then(|item| item.as_value())
        .and_then(|v| v.as_integer())
        .filter(|p| *p > 0 && *p < u16::MAX as i64);
    let port = custom
        .map(|p| p as u16)
        .unwrap_or_else(|| rpc_port(network));
    format!("http://{host}:{port}")
}

/// A dotted lookup that reports a missing key instead of panicking, handling
/// both regular tables and inline tables (`rpc.unrestricted = { ... }`).
fn lookup<'a>(doc: &'a toml_edit::DocumentMut, parts: &[&str]) -> Option<&'a toml_edit::Item> {
    let mut table: &dyn toml_edit::TableLike = doc.as_table();
    for (i, part) in parts.iter().enumerate() {
        let item = table.get(part)?;
        if i + 1 == parts.len() {
            return Some(item);
        }
        table = item.as_table_like()?;
    }
    None
}

/// What the child's own RPC says about itself, read from `get_info`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalInfo {
    pub height: u64,
    /// The height the node is syncing towards, or 0 when it is at the head.
    pub target: u64,
    pub synced: bool,
    pub busy: bool,
    pub peers_out: u64,
    pub peers_in: u64,
    /// Whether the daemon actually counts its connections. cuprated fills the
    /// counters with 0 for now, so a 0 from it means "not reported" rather
    /// than "no peers".
    pub peers_reported: bool,
    pub db_bytes: u64,
    pub tx_pool: u64,
    pub version: String,
    pub uptime: u64,
}

impl LocalInfo {
    /// Peers connected, or `None` when the daemon does not measure them.
    pub fn peers(&self) -> Option<u64> {
        self.peers_reported
            .then_some(self.peers_out + self.peers_in)
    }
}

/// Ask the child's unrestricted RPC how far it has got and who it is talking
/// to. `get_info` is what makes the pane able to say *what* it is doing
/// (`synced`, `busy`) rather than only a height.
pub async fn info(url: &str) -> Result<LocalInfo, String> {
    let client = crate::tor::proxy_builder_result(crate::tor::client_builder())?
        .build()
        .map_err(|e| format!("get_info: {e}"))?;
    let resp = client
        .get(format!("{url}/get_info"))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|e| format!("get_info: {e}"))?;
    let body = crate::read_text_limited(resp, crate::MAX_HTTP_BODY_RPC)
        .await
        .map_err(|e| format!("get_info: {e}"))?;
    parse_info(&body)
}

/// Read one `get_info` answer. Kept apart from the request so the shape of
/// the reply is testable without a node running.
fn parse_info(body: &str) -> Result<LocalInfo, String> {
    let v: serde_json::Value = serde_json::from_str(body).map_err(|e| format!("get_info: {e}"))?;
    if v["status"].as_str() != Some("OK") {
        return Err(format!("get_info: {}", v["status"].as_str().unwrap_or("?")));
    }
    let num = |key: &str| v[key].as_u64().unwrap_or(0);
    // cuprated 0.1.0-preview leaves every connection counter at 0 — its own
    // source says `TODO: implement a connection counter in axum/RPC`. A
    // daemon that is not counting RPC connections is not counting peers
    // either, so its 0s are placeholders, not a measurement. monerod always
    // counts the request it is answering, so it reports at least 1.
    let peers_reported = v["rpc_connections_count"].as_u64().is_some_and(|n| n > 0);
    Ok(LocalInfo {
        height: num("height"),
        target: num("target_height"),
        synced: v["synchronized"].as_bool().unwrap_or(false),
        busy: v["busy_syncing"].as_bool().unwrap_or(false),
        peers_out: num("outgoing_connections_count"),
        peers_in: num("incoming_connections_count"),
        peers_reported,
        db_bytes: num("database_size"),
        tx_pool: num("tx_pool_size"),
        version: v["version"].as_str().unwrap_or("").to_string(),
        uptime: v["start_time"].as_u64().unwrap_or(0),
    })
}

/// The last `want` lines of the node's log, with the tracing timestamp cut
/// off. This is the only place the node's own steps are visible: peer
/// handshakes, block downloads, cache initialisation and the reason a start
/// failed all appear here before any RPC answers.
///
/// Two files can hold them. A node this app spawns has its stdout and stderr
/// redirected to [`log_path`], while cuprated always writes its own tracing
/// files next to the chain data. Under systemd there is no redirected stdout
/// — the unit's output is in the journal — so the newest tracing file is read
/// instead. Whichever was written last wins: in child mode that is the
/// redirected log, and in service mode it is the only one.
pub fn log_lines(network: &str, want: usize) -> Vec<String> {
    let stdout_log = state_log_path(network);
    let pick = match newest_file(&node_log_dir(network)) {
        Some(tracing) if modified(&tracing) > modified(&stdout_log) => tracing,
        _ => stdout_log,
    };
    log_lines_at(&pick, want)
}

fn modified(path: &Path) -> std::time::SystemTime {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(std::time::UNIX_EPOCH)
}

fn newest_file(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| entry.metadata().is_ok_and(|meta| meta.is_file()))
        .max_by_key(|entry| {
            entry
                .metadata()
                .and_then(|meta| meta.modified())
                .unwrap_or(std::time::UNIX_EPOCH)
        })
        .map(|entry| entry.path())
}

fn log_lines_at(path: &Path, want: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = file.seek(SeekFrom::Start(len.saturating_sub(64 * 1024)));
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(strip_stamp)
        .collect();
    if lines.len() > want {
        lines.drain(..lines.len() - want);
    }
    lines
}

/// `2026-12-05T20:29:56.358772Z  INFO msg` → `INFO msg`.
fn strip_stamp(line: &str) -> String {
    let mut rest = line;
    if let Some((stamp, tail)) = line.split_once(' ') {
        let looks_like_stamp = stamp.len() > 20
            && stamp.ends_with('Z')
            && stamp[..4].chars().all(|c| c.is_ascii_digit());
        if looks_like_stamp {
            rest = tail;
        }
    }
    rest.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Cuprate's default unrestricted RPC port per network.
pub fn default_rpc_url(network: &str) -> String {
    format!("http://127.0.0.1:{}", rpc_port(network))
}

/// The URL the child will answer on, honouring a custom port in the config.
pub fn local_rpc_url(network: &str) -> String {
    rpc_url(network)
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

// -- systemd user service --------------------------------------------------

/// Where the unit for `network` lives, installed or not. A *user* unit: no
/// root, and the same `$HOME`, config file and data directory the pane shows.
fn unit_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
        .join("systemd")
        .join("user")
}

pub fn service_name(network: &str) -> String {
    format!("xmrtui-cuprate-{}.service", network.to_lowercase())
}

pub fn service_unit_path(network: &str) -> PathBuf {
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
        unit_dir().join(service_name(network))
    }
}

/// Whether the unit file exists. This is a `stat`, cheap enough for the pane
/// to ask on every draw; [`service_state`] is the one that asks systemd.
pub fn service_installed(network: &str) -> bool {
    service_unit_path(network).is_file()
}

/// What systemd says about the unit. `installed` is the file being there;
/// the other two are the user manager's answers and need it running.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServiceState {
    pub installed: bool,
    pub enabled: bool,
    pub active: bool,
}

pub fn service_state(network: &str) -> ServiceState {
    if !service_installed(network) {
        return ServiceState::default();
    }
    #[cfg(target_os = "linux")]
    {
        let unit = service_name(network);
        ServiceState {
            installed: true,
            enabled: systemctl(&["is-enabled", "--quiet", &unit]).is_ok(),
            active: systemctl(&["is-active", "--quiet", &unit]).is_ok(),
        }
    }
    #[cfg(target_os = "macos")]
    {
        let active = launchctl(&["list", &launchd_label(network)]).is_ok();
        ServiceState {
            installed: true,
            enabled: true,
            active,
        }
    }
    #[cfg(target_os = "windows")]
    {
        let enabled = schtasks(&["/Query", "/TN", &windows_task_name(network)]).is_ok();
        let active = enabled && rpc_answers(&rpc_url(network));
        ServiceState {
            installed: true,
            enabled,
            active,
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        ServiceState::default()
    }
}

#[cfg(any(target_os = "linux", test))]
use crate::os_unit::exec_arg;
#[cfg(target_os = "macos")]
use crate::os_unit::launchctl;
#[cfg(target_os = "windows")]
use crate::os_unit::schtasks;
#[cfg(target_os = "linux")]
use crate::os_unit::systemctl;
use crate::os_unit::{reject_control_chars, validate_cmd_arg, validate_network, xml_escape};

/// Write, enable and start the user service for `network`
/// (systemd user unit on Linux, launchd agent on macOS, logon task on Windows).
///
/// The service runs this same binary in its child mode, so it keeps the
/// config file, data directory and log path the pane already shows. It
/// refuses to install over a node that is already answering: two processes
/// cannot bind one RPC port, and a service that starts only to fail is worse
/// than a refusal that says why.
pub fn install_service(network: &str) -> Result<PathBuf, String> {
    let network = validate_network(network)?;
    let config = write_config_if_missing()?;
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let url = rpc_url(network);
    if port_answers(&url) {
        return Err(format!(
            "a node already answers on {url} — stop it first (`x` on /local, or stop the existing service)"
        ));
    }

    #[cfg(target_os = "linux")]
    {
        let path = service_unit_path(network);
        let content = service_unit(network, &exe, &config)?;
        crate::write_atomic(&path, content.as_bytes(), false)
            .map_err(|e| format!("write {}: {e}", path.display()))?;
        systemctl(&["daemon-reload"])?;
        if let Err(e) = systemctl(&["enable", "--now", &service_name(network)]) {
            return Err(format!(
                "{} installed at {} but did not start: {e}",
                service_name(network),
                path.display()
            ));
        }
        Ok(path)
    }

    #[cfg(target_os = "macos")]
    {
        let path = launchd_plist_path(network);
        let plist_str = path.display().to_string();
        let _ = launchctl(&["unload", &plist_str]);
        let content = launchd_plist(network, &exe, &config)?;
        crate::write_atomic(&path, content.as_bytes(), false)
            .map_err(|e| format!("write {}: {e}", path.display()))?;
        launchctl(&["load", "-w", &plist_str])?;
        Ok(path)
    }

    #[cfg(target_os = "windows")]
    {
        let path = windows_cmd_path(network);
        let content = windows_cmd_script(network, &exe, &config)?;
        crate::write_atomic(&path, content.as_bytes(), false)
            .map_err(|e| format!("write {}: {e}", path.display()))?;
        let task = windows_task_name(network);
        let tr = format!("\"{}\"", path.display());
        schtasks(&["/Create", "/F", "/SC", "ONLOGON", "/TN", &task, "/TR", &tr])?;
        let _ = schtasks(&["/Run", "/TN", &task]);
        Ok(path)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (network, exe, config);
        Err("a background node service is not supported on this OS".to_string())
    }
}

/// Stop, disable and delete the user service. The chain on disk is untouched,
/// so a later child start or reinstall resumes from the same block.
pub fn remove_service(network: &str) -> Result<PathBuf, String> {
    let network = validate_network(network)?;
    #[cfg(target_os = "linux")]
    {
        let path = service_unit_path(network);
        if !path.is_file() {
            return Err(format!("{} is not installed", service_name(network)));
        }
        let _ = systemctl(&["stop", &service_name(network)]);
        let _ = systemctl(&["disable", &service_name(network)]);
        std::fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
        systemctl(&["daemon-reload"])?;
        Ok(path)
    }

    #[cfg(target_os = "macos")]
    {
        let path = launchd_plist_path(network);
        if !path.is_file() {
            return Err(format!("{} is not installed", launchd_label(network)));
        }
        let plist_str = path.display().to_string();
        let _ = launchctl(&["unload", "-w", &plist_str]);
        std::fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
        Ok(path)
    }

    #[cfg(target_os = "windows")]
    {
        let path = windows_cmd_path(network);
        let task = windows_task_name(network);
        let _ = schtasks(&["/End", "/TN", &task]);
        let deleted = schtasks(&["/Delete", "/F", "/TN", &task]);
        if deleted.is_err() && !path.is_file() {
            return Err(format!("{task} is not installed"));
        }
        if path.is_file() {
            std::fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
        }
        Ok(path)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = network;
        Err("a background node service is not supported on this OS".to_string())
    }
}

#[allow(dead_code)]
pub fn launchd_label(network: &str) -> String {
    format!("io.xmrtui.cuprate.{}", network.to_lowercase())
}

#[allow(dead_code)]
pub fn launchd_plist_path(network: &str) -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{}.plist", launchd_label(network)))
}

include!("local_parts/01.rs");

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
