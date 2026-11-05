//! Bench: sync throughput against a daemon, so the lane and chunk
//! constants are chosen from measurement rather than guesswork.
//!
//! BLOCKS=600 LANES=8 cargo run --release -q -p xmrtui-core --example fetch_bench
//!
//! Prints blocks/s for one plain catch-up run. Point `NODE` at a node and
//! `BLOCKS` at the range you can afford to scan; a local node makes this a
//! test of our own code rather than of someone else's bandwidth. `BATCH`
//! (default: the whole range) splits it into batches, which is what the TUI
//! does and what shows allocator retention across worker threads.

use std::time::Instant;

use monero_address::Network;
use monero_simple_request_rpc::SimpleRequestTransport;
use monero_wallet::interface::ProvidesBlockchainMeta;
use xmrtui_core::wallet::{self, FetchLanes, OpenWallet};

fn env_u64(key: &str, default: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

#[tokio::main]
async fn main() {
    let url = std::env::var("NODE")
        .unwrap_or_else(|_| "http://xmr-node.cakewallet.com:18081".to_string());
    if std::env::var_os("CAP").is_some() {
        xmrtui_core::cap_malloc_arenas();
    }
    let trim = std::env::var_os("TRIM").is_some();
    let blocks = env_u64("BLOCKS", 600);
    let batch = env_u64("BATCH", blocks).max(1);
    let n_lanes = env_u64("LANES", wallet::FETCH_LANES as u64) as usize;

    let daemon = SimpleRequestTransport::with_custom_timeout(
        url.clone(),
        std::time::Duration::from_secs(60),
    )
    .await
    .expect("transport");
    let tip = daemon.latest_block_number().await.expect("tip") as u64;
    let mut lanes = FetchLanes::connect(&url, daemon, n_lanes - 1).await;
    let (keys, _) = wallet::Keys::generate_mnemonic();
    let mut w = OpenWallet::new(keys, Network::Mainnet, tip - blocks);

    let t = Instant::now();
    let mut scanned = 0u64;
    while w.scanned <= tip {
        // A node that refuses the bulk download is not a dead node: drop
        // that path and keep going, the same way the TUI does.
        let step = match wallet::sync_once(&lanes, &mut w, tip, batch).await {
            Ok(step) => step,
            Err(e) if wallet::bulk_gave_up(&e) => {
                lanes.abandon_bulk();
                lanes.rebuild(&url, n_lanes - 1).await;
                continue;
            }
            Err(e) => panic!("step: {e}"),
        };
        scanned += step.to - step.from;
        if trim {
            xmrtui_core::trim_heap();
        }
        if step.complete {
            break;
        }
    }
    let el = t.elapsed();
    println!(
        "{scanned} blocks in {el:?} ({:.1} blocks/s), {n_lanes} lanes, batch {batch}, chunk {}",
        scanned as f64 / el.as_secs_f64(),
        wallet::FETCH_CHUNK
    );
}
