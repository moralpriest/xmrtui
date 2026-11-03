//! Phase 3: in-process Cuprate node.
//!
//! Behind the `local-node` cargo feature. Linking this module makes the
//! binary AGPL-3.0 (cuprated lives under `binaries/`). Default builds stay
//! MIT and remote-only.
//!
//! The wallet talks to the embedded node over its own localhost RPC, so the
//! exact same `Daemon` client is used for remote and local nodes.

#![cfg(feature = "local-node")]

use std::path::{Path, PathBuf};

use cuprated::{config::Config, Node};

fn data_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".xmrtui").join("cuprate")
}

/// Minimal Cuprated.toml. Everything else stays at Cuprate defaults
/// (unrestricted RPC on 127.0.0.1, default ports per network).
fn write_config(dir: &Path, network: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir: {e}"))?;
    let toml = format!(
        "network = \"{network}\"\n\
         fast_sync = true\n\
         \n\
         [tracing.stdout]\n\
         level = \"warn\"\n\
         \n\
         [fs]\n\
         fast_data_directory = \"{dir}\"\n\
         slow_data_directory = \"{dir}\"\n\
         \n\
         [rpc.unrestricted]\n\
         address = \"127.0.0.1\"\n\
         enable = true\n",
        dir = dir.display(),
    );
    let path = dir.join("Cuprated.toml");
    std::fs::write(&path, toml).map_err(|e| format!("write config: {e}"))?;
    Ok(path)
}

pub fn default_rpc_url(network: &str) -> String {
    // Cuprate default unrestricted RPC ports per network.
    let port = match network {
        "Mainnet" => 18081,
        "Stagenet" => 38081,
        _ => 28081,
    };
    format!("http://127.0.0.1:{port}")
}

pub struct LocalNode {
    /// Held for the node's lifetime; dropping stops the node.
    _node: Node,
    pub rpc_url: String,
}

/// Launch an embedded Cuprate node. Syncs ~200GB on mainnet; prefer
/// Stagenet for testing. Returns when P2P + RPC are up (sync continues
/// in the background).
pub async fn launch(network: &str) -> Result<LocalNode, String> {
    let dir = data_dir().join(network.to_lowercase());
    let cfg_path = write_config(&dir, network)?;
    let mut cfg = Config::read_from_path(&cfg_path).map_err(|e| format!("config: {e}"))?;
    cuprated::config::resolve_max_memory(&mut cfg);
    let node = Node::launch(cfg)
        .await
        .map_err(|e| format!("launch: {e}"))?;
    Ok(LocalNode {
        _node: node,
        rpc_url: default_rpc_url(network),
    })
}
