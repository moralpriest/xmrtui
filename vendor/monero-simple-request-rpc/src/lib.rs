#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc = include_str!("../README.md")]

use core::{future::Future, time::Duration};
extern crate alloc;
use alloc::sync::Arc;
use std::io::Read as _;

use tokio::sync::Mutex;

use zeroize::Zeroizing;
use digest_auth::{WwwAuthenticateHeader, AuthContext};
use hyper_util::rt::tokio::TokioExecutor;
use simple_request::{
  hyper::{StatusCode, header::HeaderValue, Request},
  Response, TokioClient,
};

pub use monero_daemon_rpc::prelude;
use monero_daemon_rpc::{prelude::InterfaceError, HttpTransport, MoneroDaemon};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// Hard cap on any buffered daemon HTTP response body (32 MiB).
///
/// Ample for bulk block batches while preventing an adversarial or
/// misbehaving daemon from causing unbounded memory allocation.
const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

fn effective_response_limit(requested: Option<usize>) -> usize {
  requested.map_or(MAX_RESPONSE_BYTES, |limit| limit.min(MAX_RESPONSE_BYTES))
}

fn with_response_size_limit<R: Into<simple_request::Request>>(
  request: R,
  limit: usize,
) -> simple_request::Request {
  let mut req = request.into();
  req.set_response_size_limit(Some(limit));
  req
}

#[derive(Clone)]
enum Authentication {
  // If unauthenticated, use a single client
  Unauthenticated(TokioClient),
  // If authenticated, use a single client which supports being locked and tracks its nonce
  // This ensures that if a nonce is requested, another caller doesn't make a request invalidating
  // it
  Authenticated {
    username: Zeroizing<String>,
    password: Zeroizing<String>,
    #[expect(clippy::type_complexity)]
    connection: Arc<Mutex<(Option<(WwwAuthenticateHeader, u64)>, TokioClient)>>,
  },
  // A reverse proxy in front of the node usually asks with Basic instead.
  Basic {
    authorization: HeaderValue,
    client: TokioClient,
  },
}

impl core::fmt::Debug for Authentication {
  fn fmt(&self, fmt: &mut core::fmt::Formatter<'_>) -> Result<(), core::fmt::Error> {
    match self {
      Authentication::Unauthenticated(c) => {
        fmt.debug_struct("Unauthenticated").field("client", c).finish()
      }
      Authentication::Authenticated { username, connection, .. } => fmt
        .debug_struct("Authenticated")
        .field("username", username)
        .field("connection", connection)
        .finish_non_exhaustive(),
      Authentication::Basic { client, .. } => fmt
        .debug_struct("Basic")
        .field("client", client)
        .finish_non_exhaustive(),
    }
  }
}

/// An HTTP(S) transport to connect to a Monero daemon.
#[derive(Clone, Debug)]
pub struct SimpleRequestTransport {
  read_response_before_next_request: Arc<Mutex<()>>,
  authentication: Authentication,
  request_timeout: Duration,
}

impl SimpleRequestTransport {
  fn digest_auth_challenge(
    response: &Response<'_, TokioExecutor>,
  ) -> Result<Option<(WwwAuthenticateHeader, u64)>, InterfaceError> {
    Ok(if let Some(header) = response.headers().get("www-authenticate") {
      Some((
        digest_auth::parse(header.to_str().map_err(|_| {
          InterfaceError::InvalidInterface("www-authenticate header wasn't a string".to_owned())
        })?)
        .map_err(|_| InterfaceError::InvalidInterface("invalid digest-auth response".to_owned()))?,
        0,
      ))
    } else {
      None
    })
  }

  /// Create a new HTTP(S) RPC connection.
  ///
  /// The URL is parsed with a bespoke parser. It does not attempt to follow any specific
  /// specification, and should be used carefully accordingly. It does attempt to reasonably work
  /// with all URLs a caller would provide, and does so without a minimal amount of code (avoiding
  /// external dependencies). If your usage exhibits unexpected behavior, please open an issue to
  /// to let us know.
  ///
  /// A daemon requiring authentication may be used via including the username and password in the
  /// URL (`scheme://username:password@domain.tld`). Authentication is NOT guaranteed to be handled
  /// in constant time.
  pub async fn new(url: String) -> Result<MoneroDaemon<SimpleRequestTransport>, InterfaceError> {
    Self::with_custom_timeout(url, DEFAULT_TIMEOUT).await
  }

  /// Create a new HTTP(S) RPC connection with a custom timeout.
  ///
  /// Please refer to [`SimpleRequestTransport::new`] for more information.
  pub async fn with_custom_timeout(
    mut url: String,
    request_timeout: Duration,
  ) -> Result<MoneroDaemon<SimpleRequestTransport>, InterfaceError> {
    let authentication = if url.contains('@') {
      // Parse out the username and password
      let url_clone = Zeroizing::new(url);
      let split_url = url_clone.split('@').collect::<Vec<_>>();
      let mut userpass = split_url[0];
      url = split_url[1 ..].join("@");

      // If there was additionally a protocol string, restore that to the daemon URL
      if userpass.contains("://") {
        let split_userpass = userpass.split("://").collect::<Vec<_>>();
        if split_userpass.len() != 2 {
          Err(InterfaceError::InterfaceError(
            "invalid amount of protocol specifications".to_owned(),
          ))?;
        }
        url = split_userpass[0].to_owned() + "://" + &url;
        userpass = split_userpass[1];
      }

      let split_userpass = userpass.split(':').collect::<Vec<_>>();

      let client = TokioClient::without_connection_pool(&url)
        .map_err(|_| InterfaceError::InterfaceError("invalid URL".to_owned()))?;
      // Obtain the initial challenge, which also somewhat validates this connection
      let probe = with_response_size_limit(
        Request::post(url.clone()).body(vec![].into()).map_err(|e| {
          InterfaceError::InterfaceError(format!("couldn't make request: {e:?}"))
        })?,
        MAX_RESPONSE_BYTES,
      );
      let challenge = Self::digest_auth_challenge(
        &tokio::time::timeout(request_timeout, client.request(probe))
          .await
          .map_err(|e| InterfaceError::InterfaceError(format!("timeout reached: {e:?}")))?
          .map_err(|e| InterfaceError::InterfaceError(format!("{e:?}")))?,
      )?;
      Authentication::Authenticated {
        username: Zeroizing::new(split_userpass[0].to_owned()),
        password: Zeroizing::new(split_userpass[1 ..].join(":")),
        connection: Arc::new(Mutex::new((challenge, client))),
      }
    } else {
      Authentication::Unauthenticated(TokioClient::without_connection_pool(&url).map_err(|e| {
        InterfaceError::InternalError(format!("couldn't create client with connection pool: {e:?}"))
      })?)
    };

    MoneroDaemon::new(SimpleRequestTransport {
      read_response_before_next_request: Arc::new(Mutex::new(())),
      authentication,
      request_timeout,
    })
    .await
  }

  /// Create a new HTTP(S) RPC connection with an explicit username and
  /// password, for a node started with `--rpc-login user:pass`.
  ///
  /// One unauthenticated probe asks the node which scheme it wants: a
  /// `monerod` with `--rpc-login` answers a Digest challenge, and a reverse
  /// proxy in front of it usually answers Basic. The pair is never put in
  /// the URL, so it stays out of logs and error messages.
  pub async fn new_with_auth(
    url: String,
    username: Zeroizing<String>,
    password: Zeroizing<String>,
  ) -> Result<MoneroDaemon<SimpleRequestTransport>, InterfaceError> {
    Self::with_custom_timeout_and_auth(url, username, password, DEFAULT_TIMEOUT).await
  }

  /// [`SimpleRequestTransport::new_with_auth`] with a custom timeout.
  pub async fn with_custom_timeout_and_auth(
    url: String,
    username: Zeroizing<String>,
    password: Zeroizing<String>,
    request_timeout: Duration,
  ) -> Result<MoneroDaemon<SimpleRequestTransport>, InterfaceError> {
    let client = TokioClient::without_connection_pool(&url)
      .map_err(|_| InterfaceError::InterfaceError("invalid URL".to_owned()))?;
    let probe = with_response_size_limit(
      Request::post(url.clone())
        .body(vec![].into())
        .map_err(|e| InterfaceError::InterfaceError(format!("couldn't make request: {e:?}")))?,
      MAX_RESPONSE_BYTES,
    );
    let response = tokio::time::timeout(request_timeout, client.request(probe))
      .await
      .map_err(|e| InterfaceError::InterfaceError(format!("timeout reached: {e:?}")))?
      .map_err(|e| InterfaceError::InterfaceError(format!("{e:?}")))?;
    let challenge = response
      .headers()
      .get("www-authenticate")
      .and_then(|value| value.to_str().ok())
      .map(|value| value.to_owned());

    let authentication = if let Some(header) = challenge {
      if header.trim_start().to_ascii_lowercase().starts_with("basic") {
        let userpass =
          Zeroizing::new(format!("{}:{}", username.as_str(), password.as_str()));
        let token = base64::Engine::encode(
          &base64::engine::general_purpose::STANDARD,
          userpass.as_bytes(),
        );
        let authorization = HeaderValue::from_str(&format!("Basic {token}")).map_err(|_| {
          InterfaceError::InternalError(
            "basic-auth header wasn't a valid string for an HTTP header".to_owned(),
          )
        })?;
        Authentication::Basic {
          authorization,
          client,
        }
      } else {
        Authentication::Authenticated {
          username,
          password,
          connection: Arc::new(Mutex::new((
            Some((
              digest_auth::parse(&header).map_err(|_| {
                InterfaceError::InvalidInterface("invalid digest-auth response".to_owned())
              })?,
              0,
            )),
            client,
          ))),
        }
      }
    } else {
      // The node asked for nothing: keep the pair so a later 401 can still
      // be answered, without spending another request up front.
      Authentication::Authenticated {
        username,
        password,
        connection: Arc::new(Mutex::new((None, client))),
      }
    };

    MoneroDaemon::new(SimpleRequestTransport {
      read_response_before_next_request: Arc::new(Mutex::new(())),
      authentication,
      request_timeout,
    })
    .await
  }
}

impl SimpleRequestTransport {
  /// Send one request, answering the JSON-RPC 2.0 batch probe the way an
  /// object-only server would.
  ///
  /// `MoneroDaemon::new` asks `/json_rpc` with a two-call batch and treats any
  /// reply it cannot parse as a fatal interface error. `monerod` answers with
  /// an array; a node that only accepts single objects (Cuprate replies to an
  /// array with a plain-text HTTP 400) therefore cannot be connected to at
  /// all, even though every other route it serves is fine. Replying with the
  /// exact "parse error" object makes `new` record that batches are
  /// unsupported and carry on — which is what that field exists for.
  ///
  /// Only a batch request that came back non-JSON is rewritten, so a server
  /// which does answer batches is never affected.
  async fn inner_post(
    &self,
    route: &str,
    body: Vec<u8>,
    response_size_limit: Option<usize>,
  ) -> Result<Vec<u8>, InterfaceError> {
    const BATCH_UNSUPPORTED: &str =
      r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32700,"message":"Parse error"}}"#;

    let is_batch = route == "json_rpc"
      && body
        .iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace())
        == Some(b'[');

    let res = self.inner_post_raw(route, &body, response_size_limit).await?;

    if is_batch {
      let json = res
        .iter()
        .copied()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| b == b'{' || b == b'[');
      if !json {
        return Ok(BATCH_UNSUPPORTED.as_bytes().to_vec());
      }
    }
    Ok(res)
  }

  async fn inner_post_raw(
    &self,
    route: &str,
    body: &[u8],
    response_size_limit: Option<usize>,
  ) -> Result<Vec<u8>, InterfaceError> {
    /*
      The documentation for `monero-daemon-rpc` requires we receive the response _before_ we allow
      further requests to be made. Accordingly, we obtain a lock on a `Mutex` here to stop
      simultaneous requests from co-occurring.
    */
    let _read_response_before_next_request = self.read_response_before_next_request.lock().await;

    let request_fn = |uri| {
      let mut request = Request::post(uri)
        .body(body.to_vec().into())
        .map_err(|e| InterfaceError::InterfaceError(format!("couldn't make request: {e:?}")))?;
      /*
        Cuprate extracts JSON bodies with a framework extractor that rejects a
        body without `Content-Type: application/json` (HTTP 415). Monerod does
        not ask for the header, so it was never sent. `.bin` routes carry epee
        bytes, not JSON, and are left alone.
      */
      if !route.ends_with(".bin") {
        request.headers_mut().insert(
          "content-type",
          HeaderValue::from_static("application/json"),
        );
      }
      Ok::<_, InterfaceError>(request)
    };

    let effective_limit = effective_response_limit(response_size_limit);
    let apply_response_size_limit = |request: Request<_>| -> simple_request::Request {
      let mut request = simple_request::Request::from(request);
      request.set_response_size_limit(Some(effective_limit));
      request
    };

    async fn body_from_response(
      response: Response<'_, TokioExecutor>,
      limit: usize,
    ) -> Result<Vec<u8>, InterfaceError> {
      if let Some(raw_len) = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
      {
        let exceeds = raw_len
          .trim()
          .parse::<usize>()
          .map_or(true, |len| len > limit);
        if exceeds {
          return Err(InterfaceError::InterfaceError(
            "response exceeded size limit".to_owned(),
          ));
        }
      }
      let mut res = Vec::with_capacity(128);
      response
        .body()
        .await
        .map_err(|e| InterfaceError::InterfaceError(format!("{e:?}")))?
        .read_to_end(&mut res)
        .map_err(|e| InterfaceError::InterfaceError(format!("{e:?}")))?;
      if res.len() > limit {
        return Err(InterfaceError::InterfaceError(
          "response exceeded size limit".to_owned(),
        ));
      }
      Ok(res)
    }

    for attempt in 0 .. 2 {
      return Ok(match &self.authentication {
        Authentication::Unauthenticated(client) => {
          body_from_response(
            client
              .request(apply_response_size_limit(request_fn("/".to_owned() + route)?))
              .await
              .map_err(|e| InterfaceError::InterfaceError(format!("{e:?}")))?,
            effective_limit,
          )
          .await?
        }
        Authentication::Basic { authorization, client } => {
          let mut request = request_fn("/".to_owned() + route)?;
          request
            .headers_mut()
            .insert("Authorization", authorization.clone());
          body_from_response(
            client
              .request(apply_response_size_limit(request))
              .await
              .map_err(|e| InterfaceError::InterfaceError(format!("{e:?}")))?,
            effective_limit,
          )
          .await?
        }
        Authentication::Authenticated { username, password, connection } => {
          let mut connection_lock = connection.lock().await;

          let mut request = request_fn("/".to_owned() + route)?;

          // If we don't have an auth challenge, obtain one
          if connection_lock.0.is_none() {
            connection_lock.0 = Self::digest_auth_challenge(
              &connection_lock
                .1
                .request(apply_response_size_limit(request))
                .await
                .map_err(|e| InterfaceError::InterfaceError(format!("{e:?}")))?,
            )?;
            request = request_fn("/".to_owned() + route)?;
          }

          // Insert the challenge response, if we have a challenge
          if let Some((challenge, cnonce)) = connection_lock.0.as_mut() {
            // Update the cnonce
            // Overflow isn't a concern as this is a u64
            *cnonce += 1;

            let mut context = AuthContext::new_post::<_, _, _, &[u8]>(
              <_ as AsRef<str>>::as_ref(username),
              <_ as AsRef<str>>::as_ref(password),
              "/".to_owned() + route,
              None,
            );
            context.set_custom_cnonce(hex::encode(cnonce.to_le_bytes()));

            request.headers_mut().insert(
              "Authorization",
              HeaderValue::from_str(
                &challenge
                  .respond(&context)
                  .map_err(|_| {
                    InterfaceError::InvalidInterface(
                      "couldn't respond to digest-auth challenge".to_owned(),
                    )
                  })?
                  .to_header_string(),
              )
              .map_err(|_| {
                InterfaceError::InternalError(
                  "digest-auth challenge response wasn't a valid string for an HTTP header"
                    .to_owned(),
                )
              })?,
            );
          }

          let response = connection_lock
            .1
            .request(apply_response_size_limit(request))
            .await
            .map_err(|e| InterfaceError::InterfaceError(format!("{e:?}")));

          let (error, is_stale) = match &response {
            Err(e) => (Some(e.clone()), false),
            Ok(response) => (
              None,
              if response.status() == StatusCode::UNAUTHORIZED {
                if let Some(header) = response.headers().get("www-authenticate") {
                  header
                    .to_str()
                    .map_err(|_| {
                      InterfaceError::InvalidInterface(
                        "www-authenticate header wasn't a string".to_owned(),
                      )
                    })?
                    .contains("stale")
                } else {
                  false
                }
              } else {
                false
              },
            ),
          };

          // If the connection entered an error state, drop the cached challenge as challenges are
          // per-connection
          // We don't need to create a new connection as simple-request will for us
          if error.is_some() || is_stale {
            connection_lock.0 = None;
            // If we're not already on our second attempt, move to the next loop iteration
            // (retrying all of this once)
            if attempt == 0 {
              continue;
            }
            if let Some(e) = error {
              Err(e)?
            } else {
              debug_assert!(is_stale);
              Err(InterfaceError::InvalidInterface(
                "node claimed fresh connection had stale authentication".to_owned(),
              ))?
            }
          } else {
            body_from_response(
              response.expect("no response yet also no error?"),
              effective_limit,
            )
            .await?
          }
        }
      });
    }

    unreachable!()
  }
}

impl HttpTransport for SimpleRequestTransport {
  fn post(
    &self,
    route: &str,
    body: Vec<u8>,
    response_size_limit: Option<usize>,
  ) -> impl Send + Future<Output = Result<Vec<u8>, InterfaceError>> {
    async move {
      tokio::time::timeout(self.request_timeout, self.inner_post(route, body, response_size_limit))
        .await
        .map_err(|e| InterfaceError::InterfaceError(format!("timeout reached: {e:?}")))?
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn response_size_limit_is_always_bounded() {
    assert_eq!(effective_response_limit(None), MAX_RESPONSE_BYTES);
    assert_eq!(effective_response_limit(Some(1024)), 1024);
    assert_eq!(
      effective_response_limit(Some(MAX_RESPONSE_BYTES + 1)),
      MAX_RESPONSE_BYTES
    );
  }

  #[tokio::test]
  async fn post_enforces_default_response_size_limit_when_none() {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
      if let Ok((mut stream, _)) = listener.accept() {
        let mut req = [0u8; 4096];
        let _ = stream.read(&mut req);
        let header = format!(
          "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
          MAX_RESPONSE_BYTES + 1
        );
        let _ = stream.write_all(header.as_bytes());
      }
    });

    let url = format!("http://{addr}");
    let client = TokioClient::without_connection_pool(&url).unwrap();
    let transport = SimpleRequestTransport {
      read_response_before_next_request: Arc::new(Mutex::new(())),
      authentication: Authentication::Unauthenticated(client),
      request_timeout: Duration::from_secs(5),
    };
    let err = transport.post("get_height", vec![], None).await.unwrap_err();
    assert!(
      format!("{err:?}").contains("size limit"),
      "expected size limit error, got {err:?}"
    );
    let _ = server.join();
  }
}
