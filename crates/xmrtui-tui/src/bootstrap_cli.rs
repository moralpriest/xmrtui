//! CLI entrypoint for `xmrtui bootstrap send` and `xmrtui bootstrap receive <ticket> [--replace]`.

use std::io::{self, Write};

use qrcode::{render::unicode, QrCode};
use xmrtui_core::{
    bootstrap::{self, ReceiveProgress, SendProgress, ServiceGuard},
    local, tor,
};

const BOOTSTRAP_USAGE: &str = "\
xmrtui bootstrap — P2P mainnet node bootstrap over QUIC/UDP (iroh-blobs)

Usage:
    xmrtui bootstrap send
    xmrtui bootstrap receive <ticket> [--replace]

Options:
    --replace    Delete any existing local mainnet chain before downloading
                 (use when free disk space cannot hold both copies during staging)
    -h, --help   Print this help";

/// If invoked as `xmrtui bootstrap ...`, execute the CLI workflow and return
/// an exit code. Returns `None` for normal TUI launches.
pub fn cli_entry() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("bootstrap") {
        return None;
    }
    Some(run(&args[1..]))
}

fn run(args: &[String]) -> i32 {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{BOOTSTRAP_USAGE}");
        return 0;
    }

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("bootstrap: failed to start runtime: {e}");
            return 1;
        }
    };

    match args[0].as_str() {
        "send" => rt.block_on(run_send()),
        "receive" | "recv" => {
            let mut ticket: Option<&str> = None;
            let mut replace = false;
            for arg in &args[1..] {
                if arg == "--replace" {
                    replace = true;
                } else if !arg.starts_with('-') && ticket.is_none() {
                    ticket = Some(arg.as_str());
                } else {
                    eprintln!("bootstrap receive: unexpected argument {arg:?}");
                    return 2;
                }
            }
            let Some(ticket) = ticket else {
                eprintln!("usage: xmrtui bootstrap receive <ticket> [--replace]");
                return 2;
            };
            rt.block_on(run_receive(ticket, replace))
        }
        other => {
            eprintln!("bootstrap: unknown subcommand {other:?}\n\n{BOOTSTRAP_USAGE}");
            2
        }
    }
}

fn confirm_prompt(prompt: &str) -> bool {
    print!("{prompt} [y/N]: ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    if io::stdin().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn format_bytes(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const KIB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn render_qr(text: &str) -> Option<String> {
    let code = QrCode::new(text.as_bytes()).ok()?;
    Some(
        code.render::<unicode::Dense1x2>()
            .dark_color(unicode::Dense1x2::Light)
            .light_color(unicode::Dense1x2::Dark)
            .quiet_zone(true)
            .build(),
    )
}

async fn run_send() -> i32 {
    let mode = tor::mode();
    if let Some(warn) = bootstrap::tor_warning(mode) {
        eprintln!("{warn}");
        if mode == tor::Mode::Only && !confirm_prompt("Continue over clearnet QUIC/UDP?") {
            eprintln!("Aborted.");
            return 1;
        }
    }

    // Query height & version from a running local mainnet node before pausing it.
    let rpc = local::local_rpc_url(bootstrap::NETWORK);
    let (height, version) = match local::info(&rpc).await {
        Ok(info) => (info.height, info.version),
        Err(_) => (0, "unknown".to_string()),
    };

    let guard = match ServiceGuard::pause_if_active() {
        Ok(g) => {
            if g.was_active() {
                println!("Paused mainnet local node service for consistent snapshot.");
            }
            g
        }
        Err(e) => {
            eprintln!("bootstrap send: failed to pause local node service: {e}");
            return 1;
        }
    };

    if local::rpc_answers(&rpc) {
        eprintln!(
            "bootstrap send: a mainnet node is still answering on {rpc} — stop it first so the database is not modified mid-transfer."
        );
        let _ = guard.resume();
        return 1;
    }

    let data_root = bootstrap::mainnet_data_dir();
    println!(
        "Indexing mainnet chain in {} (zero-copy reference)...",
        data_root.display()
    );

    let session = match bootstrap::start_send(data_root, height, version, |ev| match ev {
        SendProgress::Indexing {
            files_done,
            files_total,
            bytes_done,
            bytes_total,
        } => {
            eprint!(
                "\r  indexed {files_done}/{files_total} files ({} / {})   ",
                format_bytes(bytes_done),
                format_bytes(bytes_total)
            );
            let _ = io::stderr().flush();
        }
        SendProgress::Ready { .. } => {
            eprintln!();
        }
    })
    .await
    {
        Ok(s) => s,
        Err(e) => {
            eprintln!("\nbootstrap send failed: {e}");
            let _ = guard.resume();
            return 1;
        }
    };

    println!("\nMainnet bootstrap ready!");
    println!(
        "  height: {} | files: {} | size: {}",
        session.manifest.height,
        session.manifest.file_count,
        format_bytes(session.manifest.total_bytes)
    );
    println!("\nRun on the receiving machine:\n");
    println!("  xmrtui bootstrap receive {}\n", session.ticket);
    if let Some(qr) = render_qr(&session.ticket) {
        println!("{qr}");
    }
    println!("Serving over QUIC/UDP (LAN + internet). Press Ctrl-C to stop.");

    let _ = tokio::signal::ctrl_c().await;
    println!("\nShutting down bootstrap sender...");
    session.shutdown().await;
    if guard.was_active() {
        if let Err(e) = guard.resume() {
            eprintln!("Warning: could not restart mainnet service: {e}");
        } else {
            println!("Restarted mainnet local node service.");
        }
    }
    0
}

async fn run_receive(ticket: &str, replace: bool) -> i32 {
    let mode = tor::mode();
    if let Some(warn) = bootstrap::tor_warning(mode) {
        eprintln!("{warn}");
        if mode == tor::Mode::Only && !confirm_prompt("Continue over clearnet QUIC/UDP?") {
            eprintln!("Aborted.");
            return 1;
        }
    }

    let rpc = local::local_rpc_url(bootstrap::NETWORK);
    let guard = match ServiceGuard::pause_if_active() {
        Ok(g) => {
            if g.was_active() {
                println!("Paused mainnet local node service.");
            }
            g
        }
        Err(e) => {
            eprintln!("bootstrap receive: failed to pause local node service: {e}");
            return 1;
        }
    };

    if local::rpc_answers(&rpc) {
        eprintln!(
            "bootstrap receive: a mainnet node is still answering on {rpc} — stop it first before replacing the database."
        );
        let _ = guard.resume();
        return 1;
    }

    let data_root = bootstrap::mainnet_data_dir();
    let has_existing = local::has_chain(bootstrap::NETWORK);

    let res = bootstrap::receive_chain(
        ticket,
        data_root,
        replace,
        move |manifest| {
            println!("\nBootstrap manifest verified:");
            println!("  network:          {}", manifest.network);
            println!("  height:           {}", manifest.height);
            println!("  cuprated version: {}", manifest.cuprated_version);
            println!(
                "  size:             {} ({} files)",
                format_bytes(manifest.total_bytes),
                manifest.file_count
            );
            println!(
                "\nTRUST WARNING: Importing a raw Cuprate database skips block verification from genesis."
            );
            println!("Only accept a bootstrap from a person or machine you trust.");
            if has_existing {
                if replace {
                    println!(
                        "Note: --replace will delete your existing local mainnet chain before downloading."
                    );
                } else {
                    println!(
                        "Note: your existing local mainnet chain will be replaced once 100% is verified."
                    );
                }
            }
            if !confirm_prompt("Proceed with mainnet bootstrap download?") {
                return Err("aborted by user".to_string());
            }
            Ok(())
        },
        |ev| match ev {
            ReceiveProgress::Connecting => {
                println!("Connecting to sender over QUIC/UDP...");
            }
            ReceiveProgress::ManifestVerified(_) => {}
            ReceiveProgress::Downloading {
                bytes_done,
                bytes_total,
            } => {
                if bytes_done == 0 {
                    println!(
                        "Downloading {} into staging (.incoming-mainnet/, resumable)...",
                        format_bytes(bytes_total)
                    );
                } else {
                    println!("Download verified ({}).", format_bytes(bytes_done));
                }
            }
            ReceiveProgress::Exporting {
                files_done,
                files_total,
            } => {
                eprint!("\r  exporting {files_done}/{files_total} files...   ");
                let _ = io::stderr().flush();
            }
            ReceiveProgress::Swapping => {
                eprintln!();
                println!("Swapping verified chain into place...");
            }
            ReceiveProgress::Done(m) => {
                println!(
                    "Mainnet bootstrap complete! Installed {} ({} files, height {}).",
                    format_bytes(m.total_bytes),
                    m.file_count,
                    m.height
                );
            }
        },
    )
    .await;

    let code = match res {
        Ok(_) => 0,
        Err(e) => {
            eprintln!("bootstrap receive failed: {e}");
            1
        }
    };

    if guard.was_active() {
        if let Err(e) = guard.resume() {
            eprintln!("Warning: could not restart mainnet service: {e}");
        } else {
            println!("Restarted mainnet local node service.");
        }
    }
    code
}
