
/// A plain TCP connect: the cheapest proof the proxy is listening.
async fn probe(proxy: &str, wait: Duration) -> Result<(), String> {
    match tokio::time::timeout(wait, TcpStream::connect(proxy)).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(format!("tor socks {proxy}: {e} (is tor running?)")),
        Err(_) => Err(format!(
            "tor socks {proxy}: not answering (is tor running?)"
        )),
    }
}

type BridgeMap = HashMap<(String, String), (String, tokio::task::AbortHandle)>;

fn bridges() -> &'static Mutex<BridgeMap> {
    static BRIDGES: OnceLock<Mutex<BridgeMap>> = OnceLock::new();
    BRIDGES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Drop all cached loopback bridges and abort their accept loops.
pub(crate) fn clear_bridges() {
    let mut map = bridges().lock().unwrap_or_else(|e| e.into_inner());
    for (_, (_, abort)) in map.drain() {
        abort.abort();
    }
}

/// Accept HTTP connections on the bridge and tunnel each through SOCKS.
async fn serve(listener: TcpListener, host: String, port: u16, proxy: String) {
    loop {
        let Ok((mut inbound, _)) = listener.accept().await else {
            return;
        };
        let host = host.clone();
        let proxy = proxy.clone();
        tokio::spawn(async move {
            let Ok(mut outbound) = socks_connect(&proxy, &host, port).await else {
                return;
            };
            let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
        });
    }
}

/// Open a TCP tunnel to `host:port` through the SOCKS5 proxy at `proxy`.
///
/// The name is sent to the proxy unresolved (ATYP 3), which is the only
/// way an onion name can work at all.
pub async fn socks_connect(proxy: &str, host: &str, port: u16) -> Result<TcpStream, String> {
    let mut stream = tokio::time::timeout(SOCKS_TIMEOUT, TcpStream::connect(proxy))
        .await
        .map_err(|_| format!("tor socks {proxy}: timed out (is tor running?)"))?
        .map_err(|e| format!("tor socks {proxy}: {e} (is tor running?)"))?;
    tokio::time::timeout(SOCKS_TIMEOUT, handshake(&mut stream, host, port))
        .await
        .map_err(|_| format!("tor socks {proxy}: handshake timed out"))??;
    Ok(stream)
}

async fn handshake(stream: &mut TcpStream, host: &str, port: u16) -> Result<(), String> {
    // Greeting: version 5, one method, "no authentication".
    stream
        .write_all(&[5, 1, 0])
        .await
        .map_err(|e| format!("socks greeting: {e}"))?;
    let mut reply = [0u8; 2];
    stream
        .read_exact(&mut reply)
        .await
        .map_err(|e| format!("socks greeting: {e}"))?;
    if reply[0] != 5 || reply[1] != 0 {
        return Err(format!(
            "socks: proxy wants authentication ({:02x}{:02x})",
            reply[0], reply[1]
        ));
    }

    // CONNECT, with the name sent as a domain so the proxy resolves it.
    let mut request = vec![5, 1, 0, 3];
    let name = host.as_bytes();
    let len = u8::try_from(name.len()).map_err(|_| "socks: hostname too long".to_string())?;
    request.push(len);
    request.extend_from_slice(name);
    request.extend_from_slice(&port.to_be_bytes());
    stream
        .write_all(&request)
        .await
        .map_err(|e| format!("socks connect: {e}"))?;

    let mut head = [0u8; 4];
    stream
        .read_exact(&mut head)
        .await
        .map_err(|e| format!("socks connect: {e}"))?;
    if head[0] != 5 || head[1] != 0 {
        return Err(match head[1] {
            1 => "socks: general failure".to_string(),
            2 => "socks: connection not allowed".to_string(),
            3 => "socks: network unreachable".to_string(),
            4 => "socks: host unreachable".to_string(),
            5 => "socks: connection refused".to_string(),
            6 => "socks: ttl expired".to_string(),
            7 => "socks: command not supported".to_string(),
            8 => "socks: address type not supported".to_string(),
            other => format!("socks: connect failed ({other})"),
        });
    }
    // Consume the bound address and port before the tunnel is clean.
    let skip = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut len = [0u8; 1];
            stream
                .read_exact(&mut len)
                .await
                .map_err(|e| format!("socks reply: {e}"))?;
            usize::from(len[0])
        }
        other => return Err(format!("socks: bad address type {other}")),
    };
    let mut junk = vec![0u8; skip + 2];
    stream
        .read_exact(&mut junk)
        .await
        .map_err(|e| format!("socks reply: {e}"))?;
    Ok(())
}
