//! Headless session: open a wallet, connect a daemon, catch up, act.
//!
//! The TUI drives `wallet::*` from its own 100ms render loop and keeps
//! the daemon handle in `Shared`. Anything *without* a terminal — the MCP
//! server, a cron job, a script — needs the same three steps and none of
//! the drawing. That is this module, and it is the only place a wallet is
//! unlocked without a human typing a password.
//!
//! Secrets never come from argv: `ps` shows command lines to every user
//! on the box. They come from the environment, and a file is preferred
//! over the variable itself.

use std::path::PathBuf;

use monero_address::Network;
use monero_simple_request_rpc::SimpleRequestTransport;
use monero_wallet::{address::MoneroAddress, interface::ProvidesBlockchainMeta};

use crate::wallet::{self, Daemon, FetchLanes, OpenWallet, SendResult, FETCH_LANES};

/// Default blocks per scan batch when headless. The TUI keeps batches
/// small so its render loop can read the balance between them; there is
/// no render loop here so nothing starves while it catches up.
pub const DEFAULT_BATCH: u64 = 500;

pub fn network_name(n: Network) -> &'static str {
    match n {
        Network::Mainnet => "Mainnet",
        Network::Stagenet => "Stagenet",
        Network::Testnet => "Testnet",
    }
}

pub fn network_from_name(s: &str) -> Result<Network, String> {
    match s.trim().to_lowercase().as_str() {
        "mainnet" | "main" | "" => Ok(Network::Mainnet),
        "stagenet" | "stage" => Ok(Network::Stagenet),
        "testnet" | "test" => Ok(Network::Testnet),
        other => Err(format!(
            "unknown network {other:?} (mainnet|stagenet|testnet)"
        )),
    }
}

/// Wallet file for a headless run: `XMRTUI_WALLET` is either a path to a
/// `.xmrw` file or a bare name inside `~/.xmrtui/wallets`.
pub fn wallet_path_from_env() -> Result<PathBuf, String> {
    let raw = std::env::var("XMRTUI_WALLET").map_err(|_| {
        "XMRTUI_WALLET is not set — give it a .xmrw path or a wallet name".to_string()
    })?;
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("XMRTUI_WALLET is set but empty".to_string());
    }
    let p = PathBuf::from(raw);
    Ok(if p.extension().is_some() {
        p
    } else {
        wallet::default_file(raw)
    })
}

/// Wallet password: `XMRTUI_PASSWORD_FILE` first (a file is not visible
/// in `/proc/<pid>/environ` to other processes the way the variable is),
/// then `XMRTUI_PASSWORD`.
pub fn password_from_env() -> Result<zeroize::Zeroizing<String>, String> {
    if let Ok(path) = std::env::var("XMRTUI_PASSWORD_FILE") {
        let path = path.trim();
        if !path.is_empty() {
            let raw = zeroize::Zeroizing::new(
                std::fs::read_to_string(path).map_err(|e| format!("XMRTUI_PASSWORD_FILE: {e}"))?,
            );
            // Trailing newline from `echo`/editors is not part of it.
            let pass = raw.trim_end_matches(['\n', '\r']).to_string();
            if pass.is_empty() {
                return Err("XMRTUI_PASSWORD_FILE is empty".to_string());
            }
            return Ok(zeroize::Zeroizing::new(pass));
        }
    }
    if let Ok(pass) = std::env::var("XMRTUI_PASSWORD") {
        if !pass.is_empty() {
            return Ok(zeroize::Zeroizing::new(pass));
        }
    }
    Err("no wallet password — set XMRTUI_PASSWORD_FILE (preferred) or XMRTUI_PASSWORD".to_string())
}

/// A daemon URL: `XMRTUI_DAEMON`, else the curated localhost entry.
///
/// Any login in the URL or in `XMRTUI_DAEMON_LOGIN` is taken out and kept
/// in the node-auth store; the returned string is safe to show and save.
pub fn daemon_url_from_env() -> String {
    let raw = std::env::var("XMRTUI_DAEMON")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "http://127.0.0.1:18081".to_string());
    crate::node_auth::adopt(&raw)
}

/// An open wallet with a live daemon connection.
pub struct Session {
    pub wallet: OpenWallet,
    pub daemon: Daemon,
    /// The same daemon over several connections, so a sync is not one
    /// round trip at a time.
    pub lanes: FetchLanes,
    pub network: Network,
    pub daemon_url: String,
    /// Chain tip as of the last `refresh_tip`.
    pub tip: u64,
}

impl Session {
    /// Connect a daemon. Separate from `open` so a caller can fail on a
    /// bad URL before it touches the wallet file.
    pub async fn connect(daemon_url: &str) -> Result<Daemon, String> {
        Self::connect_with_timeout(daemon_url, std::time::Duration::from_secs(30)).await
    }

    /// [`Session::connect`] with an explicit request timeout, for a probe
    /// that must not wait the full dial budget on a silent node.
    ///
    /// A stored login is proved with one small call before the transport
    /// is built: the transport treats a 401 body as an ordinary reply, so
    /// a wrong password would otherwise look like a node oddity rather
    /// than a login problem.
    pub async fn connect_with_timeout(
        daemon_url: &str,
        timeout: std::time::Duration,
    ) -> Result<Daemon, String> {
        let url = crate::node_auth::adopt(daemon_url);
        let creds = crate::node_auth::lookup(&url);
        if creds.is_some() {
            crate::node_auth::verify(&url)
                .await
                .map_err(|e| format!("connect {url}: {e}"))?;
        }
        // A `.onion` daemon comes back as a loopback bridge (see `tor`),
        // and `only` mode refuses a clearnet host here rather than later.
        let dial = crate::tor::dial(&url)
            .await
            .map_err(|e| format!("connect {url}: {e}"))?;
        // `SimpleRequestTransport::new` hands back the ready-made
        // `MoneroDaemon<SimpleRequestTransport>` client, not a transport.
        let connected = match &creds {
            Some(c) => {
                SimpleRequestTransport::with_custom_timeout_and_auth(
                    dial,
                    zeroize::Zeroizing::new(c.user().to_string()),
                    zeroize::Zeroizing::new(c.pass().to_string()),
                    timeout,
                )
                .await
            }
            None => SimpleRequestTransport::with_custom_timeout(dial, timeout).await,
        };
        connected.map_err(|e| format!("connect {url}: {e}"))
    }

    /// Open `wallet_file` and connect `daemon_url`. Does no scanning —
    /// call `sync` when you actually want the balance to be true.
    pub async fn open(
        wallet_file: &std::path::Path,
        password: &str,
        network: Network,
        daemon_url: &str,
    ) -> Result<Self, String> {
        let wallet = wallet::open_locked(wallet_file, password, Some(network))?;
        let daemon_url = crate::node_auth::adopt(daemon_url);
        let daemon =
            Self::connect_with_timeout(&daemon_url, std::time::Duration::from_secs(30)).await?;
        // Extra connections are best-effort: if the node only allows one,
        // the sync is slower rather than dead.
        let lanes = FetchLanes::connect(&daemon_url, daemon.clone(), FETCH_LANES - 1).await;
        Ok(Self {
            wallet,
            daemon,
            lanes,
            network,
            daemon_url,
            tip: 0,
        })
    }

    /// Open using only the environment. This is the headless entry point.
    pub async fn from_env() -> Result<Self, String> {
        let path = wallet_path_from_env()?;
        let password = password_from_env()?;
        let network = network_from_name(&std::env::var("XMRTUI_NETWORK").unwrap_or_default())?;
        let url = daemon_url_from_env();
        Self::open(&path, &password, network, &url).await
    }

    pub fn address(&self) -> String {
        self.wallet.address()
    }

    pub fn file(&self) -> String {
        self.wallet.file.display().to_string()
    }

    pub fn balance(&self) -> u64 {
        self.wallet.balance()
    }

    pub fn unlocked_balance(&self) -> u64 {
        self.wallet.unlocked_balance(self.tip)
    }

    pub async fn refresh_tip(&mut self) -> Result<u64, String> {
        let tip = self
            .daemon
            .latest_block_number()
            .await
            .map_err(|e| format!("tip: {e}"))? as u64;
        self.tip = tip;
        Ok(tip)
    }

    /// Scan toward the tip, at most `max_batches` batches so a caller
    /// waiting on a tool call can't be held hostage by a first sync of
    /// the whole chain. Returns `(new_outputs, fully_synced)`: the second
    /// is true only when no gap is left, not merely when the recent
    /// window is current.
    pub async fn sync(&mut self, batch: u64, max_batches: u32) -> Result<(u64, bool), String> {
        let tip = self.refresh_tip().await?;
        // A wallet generated here cannot hold funds from before it existed,
        // so it starts at the block after the tip instead of at genesis. The
        // tip is only knowable here, which is why it is applied here.
        if self.wallet.start_at_tip {
            let h = tip.saturating_add(1);
            self.wallet.restore_height = h;
            self.wallet.scanned = h;
            self.wallet.start_at_tip = false;
            wallet::save(&self.wallet)?;
        }
        // A restore hint (date or txid) can only be answered by a daemon.
        // Resolve it before the first batch so a headless sync never starts
        // at block 0 just because the UI could not ask.
        if !self.wallet.start_hint.is_empty() {
            let hint = self.wallet.start_hint.clone();
            let h = wallet::resolve_restore_start(&self.daemon_url, &hint, tip).await?;
            self.wallet.restore_height = h;
            self.wallet.scanned = h;
            self.wallet.start_hint.clear();
            wallet::save(&self.wallet)?;
        }
        // Older files kept no block times. A few heights per call so the
        // scan is not held up by a long history; each is fetched once.
        // Best-effort: a node that will not serve a block must not stop a
        // sync that otherwise works.
        if wallet::backfill_times(&self.daemon, &mut self.wallet, wallet::TIME_BACKFILL_MAX)
            .await
            .unwrap_or(0)
            > 0
        {
            wallet::save(&self.wallet)?;
        }
        // Older files recorded an outgoing amount with the network fee
        // still inside it. Ask for a few fees per call so the rows correct
        // themselves as the wallet syncs, without a full rescan.
        if wallet::backfill_fees(&self.daemon, &mut self.wallet, wallet::FEE_BACKFILL_MAX)
            .await
            .unwrap_or(0)
            > 0
        {
            wallet::save(&self.wallet)?;
        }
        // Old files also named an outgoing row after the transaction that
        // funded the spent output, one row per input. Recover the spend
        // from the block the row was seen in so the history names what the
        // chain does.
        if wallet::repair_outgoing_history(
            &self.daemon,
            &mut self.wallet,
            wallet::OUTGOING_REPAIR_MAX,
        )
        .await
        .unwrap_or(0)
            > 0
        {
            wallet::save(&self.wallet)?;
        }
        // A pending send that never reached a block or a pool is not a
        // payment: drop the row and give its inputs back to the balance.
        let pending = self.wallet.pending_outgoing();
        if !pending.is_empty() {
            if let Ok(outcomes) = wallet::check_pending_outgoing(&self.daemon_url, &pending).await {
                if self.wallet.settle_pending(&outcomes) > 0 {
                    wallet::save(&self.wallet)?;
                }
            }
        }
        let mut new_outputs = 0u64;
        let mut batches = 0u32;
        // The same two-phase order the TUI uses: near the tip first, then
        // the older history. `synced` means both are done, not just that
        // the recent window is current.
        while batches < max_batches {
            let before = self.wallet.scanned + self.wallet.fast.map_or(0, |f| f.done);
            let step = wallet::sync_once(&self.lanes, &mut self.wallet, tip, batch).await?;
            new_outputs += step.new_outputs as u64;
            batches += 1;
            // A widened subaddress range moved the cursor back, so the
            // step looks like backwards progress. Keep going: the next
            // batch reads again with the wider keys. `max_batches` still
            // bounds the call.
            if step.widened {
                continue;
            }
            // No forward progress anywhere would loop forever.
            let after = self.wallet.scanned + self.wallet.fast.map_or(0, |f| f.done);
            if after <= before {
                break;
            }
            if step.complete {
                break;
            }
        }
        // Persist the scan cursor, so a restart doesn't rescan it all.
        wallet::save(&self.wallet)?;
        Ok((
            new_outputs,
            !self.wallet.is_partial() && self.wallet.scanned > tip,
        ))
    }

    /// Build, sign, publish and persist. Sends `amount` piconero.
    pub async fn send(&mut self, dest: &str, amount: u64) -> Result<SendResult, String> {
        self.send_from(dest, amount, wallet::SendSource::Aggregate)
            .await
    }

    /// [`Session::send`] from a chosen address (or subaddress), with
    /// change returning to that address.
    pub async fn send_from(
        &mut self,
        dest: &str,
        amount: u64,
        source: wallet::SendSource,
    ) -> Result<SendResult, String> {
        if amount == 0 {
            return Err("amount is zero".to_string());
        }
        let addr = MoneroAddress::from_str(self.network, dest.trim()).map_err(|_| {
            format!(
                "not a {} address",
                network_name(self.network).to_lowercase()
            )
        })?;
        if addr.to_string() == self.wallet.address() {
            return Err("refusing self-send — change handles that".to_string());
        }
        if let Some(index) = source.address() {
            if let Some(own) = self.wallet.address_for(Some(index)) {
                if addr.to_string() == own {
                    return Err("refusing self-send — change handles that".to_string());
                }
            }
        }
        if self.tip == 0 {
            self.refresh_tip().await?;
        }
        let res = wallet::build_and_send_from(
            &self.daemon,
            &mut self.wallet,
            &[(addr, amount)],
            self.tip,
            wallet::FeeLevel::Normal.priority(),
            source,
        )
        .await?;
        wallet::save(&self.wallet)?;
        Ok(res)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_names_round_trip() {
        for (name, want) in [
            ("mainnet", Network::Mainnet),
            ("MAIN", Network::Mainnet),
            ("", Network::Mainnet),
            ("stagenet", Network::Stagenet),
            ("stage", Network::Stagenet),
            ("testnet", Network::Testnet),
            ("test", Network::Testnet),
        ] {
            assert_eq!(network_from_name(name).unwrap(), want, "input {name:?}");
        }
        assert!(network_from_name("regtest").is_err());
    }

    #[test]
    fn network_name_matches_from_name() {
        for n in [Network::Mainnet, Network::Stagenet, Network::Testnet] {
            assert_eq!(network_from_name(network_name(n)).unwrap(), n);
        }
    }
}
