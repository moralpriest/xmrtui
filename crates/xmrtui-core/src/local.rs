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

#[cfg(test)]
mod tests {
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
}
