//! Manual check for the local-node parent path: start, probe, stop.
//!
//! `cargo run -p xmrtui-core --example launch_node -- Stagenet`

fn main() {
    // The node child is this same executable, so it must be handled before
    // any runtime exists.
    if let Some(code) = xmrtui_core::local::child_entry() {
        std::process::exit(code);
    }
    let network = std::env::args().nth(1).unwrap_or_else(|| "Stagenet".into());
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    rt.block_on(async {
        match xmrtui_core::local::launch(&network).await {
            Ok(node) => {
                println!("node up at {}", node.rpc_url);
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                drop(node);
                println!("stop requested");
            }
            Err(e) => {
                eprintln!("launch failed: {e}");
                std::process::exit(1);
            }
        }
    });
}
