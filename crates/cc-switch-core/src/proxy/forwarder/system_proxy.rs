use super::{map_reqwest_send_error, ProxyError};
use reqwest::{Client, RequestBuilder, Response};
use tokio::time::Instant;

/// Retry only a refused connection with a fresh system-proxy snapshot. Keep the
/// original deadline; dropping this future cancels both the send and the retry.
pub(super) async fn send_with_proxy_refresh(
    mut client: Client,
    build: impl Fn(&Client) -> RequestBuilder,
    deadline: Instant,
    allow_refresh: bool,
    refresh: impl FnOnce() -> Option<(Client, u64)>,
    adopt: impl FnOnce(Client, u64),
) -> Result<Response, ProxyError> {
    let mut refresh = Some(refresh);
    let mut generation = None;
    loop {
        let sent = tokio::time::timeout_at(deadline, build(&client).send())
            .await
            .map_err(|_| ProxyError::Timeout("Upstream response headers timeout".into()))?;
        match sent {
            Ok(response) => {
                if let Some(generation) = generation {
                    adopt(client, generation);
                }
                return Ok(response);
            }
            Err(error) => {
                let fresh = if allow_refresh
                    && Instant::now() < deadline
                    && error.is_connect()
                    && !error.is_timeout()
                    && crate::proxy::error::is_connection_refused(&error)
                {
                    refresh.take().and_then(|refresh| refresh())
                } else {
                    None
                };
                if let Some((fresh, next_generation)) = fresh {
                    client = fresh;
                    generation = Some(next_generation);
                } else {
                    return Err(map_reqwest_send_error(error));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    fn proxy_client(address: std::net::SocketAddr) -> Client {
        Client::builder()
            .no_proxy()
            .proxy(reqwest::Proxy::all(format!("http://{address}")).unwrap())
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap()
    }
    async fn refused_client() -> Client {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        proxy_client(listener.local_addr().unwrap())
    }

    #[tokio::test]
    async fn changed_snapshot_retries_once_preserving_request_and_no_redirects() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fresh = proxy_client(listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            loop {
                let mut chunk = [0; 1024];
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                request.extend_from_slice(&chunk[..n]);
                if request.ends_with(b"payload") {
                    break;
                }
            }
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with("POST http://upstream.invalid/path"));
            assert!(request.contains("x-test: retained"));
            socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://never-follow.invalid\r\nContent-Length: 0\r\n\r\n").await.unwrap();
        });
        let refreshes = AtomicUsize::new(0);
        let adopted = AtomicUsize::new(0);
        let response = send_with_proxy_refresh(
            refused_client().await,
            |client| {
                client
                    .post("http://upstream.invalid/path")
                    .header("x-test", "retained")
                    .body("payload")
            },
            Instant::now() + Duration::from_secs(3),
            true,
            || {
                refreshes.fetch_add(1, Ordering::SeqCst);
                Some((fresh, 7))
            },
            |_, generation| {
                adopted.store(generation as usize, Ordering::SeqCst);
            },
        )
        .await
        .unwrap();
        assert_eq!(response.status(), 302);
        assert_eq!(refreshes.load(Ordering::SeqCst), 1);
        assert_eq!(adopted.load(Ordering::SeqCst), 7);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn explicit_proxy_and_direct_paths_do_not_refresh_and_retry_is_bounded() {
        for allowed in [false, true] {
            let refreshes = AtomicUsize::new(0);
            let fresh = refused_client().await;
            assert!(send_with_proxy_refresh(
                refused_client().await,
                |client| client.get("http://upstream.invalid"),
                Instant::now() + Duration::from_secs(3),
                allowed,
                || {
                    refreshes.fetch_add(1, Ordering::SeqCst);
                    Some((fresh, 1))
                },
                |_, _| panic!("failed clients must not be adopted")
            )
            .await
            .is_err());
            assert_eq!(refreshes.load(Ordering::SeqCst), usize::from(allowed));
        }
    }

    #[tokio::test]
    async fn header_timeout_and_cancellation_do_not_refresh() {
        for cancel in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let client = proxy_client(listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (socket, _) = listener.accept().await.unwrap();
                let _socket = socket;
                std::future::pending::<()>().await;
            });
            let duration = if cancel {
                Duration::from_secs(3)
            } else {
                Duration::from_millis(30)
            };
            let send = send_with_proxy_refresh(
                client,
                |client| client.get("http://upstream.invalid"),
                Instant::now() + duration,
                true,
                || panic!("must not refresh"),
                |_, _| panic!("must not adopt"),
            );
            let result = tokio::time::timeout(Duration::from_millis(100), send).await;
            if cancel {
                assert!(result.is_err());
            } else {
                assert!(matches!(result.unwrap(), Err(ProxyError::Timeout(_))));
            }
            server.abort();
        }
    }

    #[tokio::test]
    async fn interrupted_response_body_is_never_replayed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = proxy_client(listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            socket.read(&mut request).await.unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\nx")
                .await
                .unwrap();
        });
        let response = send_with_proxy_refresh(
            client,
            |client| client.get("http://upstream.invalid"),
            Instant::now() + Duration::from_secs(3),
            true,
            || panic!("must not refresh"),
            |_, _| panic!("must not adopt"),
        )
        .await
        .unwrap();
        assert!(response.bytes().await.is_err());
        server.await.unwrap();
    }
}
