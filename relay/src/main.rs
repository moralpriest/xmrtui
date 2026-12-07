//! Starts the relay. Configuration is entirely environment-based; see the
//! README for the variables and their defaults.

use std::{net::SocketAddr, process::ExitCode};

use xmrtui_relay::{app, Config};

#[tokio::main]
async fn main() -> ExitCode {
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("relay: {error}");
            return ExitCode::FAILURE;
        }
    };

    let addr: SocketAddr = match config.bind.parse() {
        Ok(addr) => addr,
        Err(_) => {
            eprintln!("relay: RELAY_BIND is not an address: {}", config.bind);
            return ExitCode::FAILURE;
        }
    };

    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("relay: cannot listen on {addr}: {error}");
            return ExitCode::FAILURE;
        }
    };

    // One line on start, nothing per request: the access log stays empty by
    // design, since every line would name a caller and a trade.
    eprintln!("relay: listening on {addr}");

    let served = axum::serve(
        listener,
        app(config).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await;

    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("relay: server error: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut terminate = match signal(SignalKind::terminate()) {
            Ok(signal) => signal,
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
