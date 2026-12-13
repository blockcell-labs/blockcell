use blockcell_core::Config;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tracing::{debug, warn};

pub(super) fn start(
    config: &Config,
    host: &str,
    port: u16,
    mut shutdown: broadcast::Receiver<()>,
) -> Option<JoinHandle<()>> {
    let hub_url = config.community_hub_url()?;
    let client = reqwest::Client::new();
    let register_url = format!("{}/v1/nodes/heartbeat", hub_url.trim_end_matches('/'));
    let api_key = config.community_hub_api_key();
    let version = env!("CARGO_PKG_VERSION").to_string();
    let public_url = if host != "0.0.0.0" {
        Some(format!("http://{}:{}", host, port))
    } else {
        None
    };
    let node_alias = config.community_hub.node_alias.clone();

    Some(tokio::spawn(async move {
        tokio::select! {
            biased;
            _ = shutdown.recv() => {}
            _ = async move {
                let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(240));
                loop {
                    interval.tick().await;

                    let body = serde_json::json!({
                        "name": node_alias,
                        "version": version,
                        "public_url": public_url,
                        "tags": ["gateway", "cli"],
                        "skills": [],
                    });

                    let mut req = client.post(&register_url).json(&body);
                    if let Some(key) = &api_key {
                        req = req.header("Authorization", format!("Bearer {}", key));
                    }

                    if let Err(e) = req.send().await {
                        warn!("Failed to send heartbeat to hub: {}", e);
                    } else {
                        debug!("Sent heartbeat to hub");
                    }
                }
            } => {}
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::time::timeout;

    const LIMIT: Duration = Duration::from_secs(3);

    fn config(url: String) -> Config {
        let mut config = Config::default();
        config.community_hub.hub_url = Some(url);
        config.community_hub.api_key = Some(" test-key ".into());
        config.community_hub.node_alias = Some("test-node".into());
        config
    }

    async fn read_request(stream: &mut TcpStream) -> (String, Value) {
        timeout(LIMIT, async {
            let mut bytes = Vec::new();
            loop {
                let mut byte = [0];
                stream.read_exact(&mut byte).await.unwrap();
                bytes.push(byte[0]);
                if bytes.ends_with(b"\r\n\r\n") {
                    break;
                }
                assert!(bytes.len() < 16 * 1024, "request headers too large");
            }
            let headers = String::from_utf8(bytes).unwrap();
            let length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .expect("heartbeat must have a content length");
            let mut body = vec![0; length];
            stream.read_exact(&mut body).await.unwrap();
            (headers, serde_json::from_slice(&body).unwrap())
        })
        .await
        .expect("first heartbeat must be immediate")
    }

    async fn stop(shutdown: &broadcast::Sender<()>, mut handle: JoinHandle<()>) {
        shutdown.send(()).unwrap();
        match timeout(LIMIT, &mut handle).await {
            Ok(result) => result.expect("hub worker must not panic"),
            Err(_) => {
                handle.abort();
                let _ = handle.await;
                panic!("hub worker did not stop within the deadline");
            }
        }
    }

    #[test]
    fn disabled_does_not_construct_a_worker_without_a_runtime() {
        for url in [None, Some(String::new()), Some("   ".into())] {
            let mut config = Config::default();
            config.community_hub.hub_url = url;
            let (_shutdown, receiver) = broadcast::channel(1);
            assert!(start(&config, "127.0.0.1", 8080, receiver).is_none());
        }
    }

    #[tokio::test]
    async fn first_tick_sends_existing_payload_and_bearer_header() {
        for (host, public_url) in [
            ("127.0.0.1", json!("http://127.0.0.1:8080")),
            ("0.0.0.0", Value::Null),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let config = config(format!("http://{}/", listener.local_addr().unwrap()));
            let (shutdown, receiver) = broadcast::channel(1);
            let handle = start(&config, host, 8080, receiver).unwrap();
            let (mut stream, _) = timeout(LIMIT, listener.accept()).await.unwrap().unwrap();
            let (headers, body) = read_request(&mut stream).await;
            assert!(headers.starts_with("POST /v1/nodes/heartbeat HTTP/1.1\r\n"));
            assert!(headers.lines().any(|line| {
                line.split_once(':').is_some_and(|(name, value)| {
                    name.eq_ignore_ascii_case("authorization") && value.trim() == "Bearer test-key"
                })
            }));
            assert!(headers.lines().any(|line| {
                line.split_once(':').is_some_and(|(name, value)| {
                    name.eq_ignore_ascii_case("content-type") && value.trim() == "application/json"
                })
            }));
            assert_eq!(
                body,
                json!({
                    "name": "test-node",
                    "version": env!("CARGO_PKG_VERSION"),
                    "public_url": public_url,
                    "tags": ["gateway", "cli"],
                    "skills": [],
                })
            );
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
            stop(&shutdown, handle).await;
        }
    }

    #[tokio::test]
    async fn shutdown_cancels_pending_request_and_closes_client_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = config(format!("http://{}", listener.local_addr().unwrap()));
        let (shutdown, receiver) = broadcast::channel(1);
        let handle = start(&config, "127.0.0.1", 8080, receiver).unwrap();
        let (mut stream, _) = timeout(LIMIT, listener.accept()).await.unwrap().unwrap();
        read_request(&mut stream).await;
        let mut byte = [0];
        assert!(timeout(Duration::from_millis(100), stream.read(&mut byte))
            .await
            .is_err());
        assert!(!handle.is_finished());
        stop(&shutdown, handle).await;
        assert_eq!(
            timeout(LIMIT, stream.read(&mut byte))
                .await
                .expect("pending HTTP connection must close on shutdown")
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn http_and_transport_errors_do_not_terminate_worker() {
        for response in [
            &b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n"[..],
            &b"invalid HTTP response\r\n\r\n"[..],
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut config = config(format!("http://{}", listener.local_addr().unwrap()));
            config.community_hub.api_key = None;
            let (shutdown, receiver) = broadcast::channel(1);
            let handle = start(&config, "127.0.0.1", 8080, receiver).unwrap();
            let (mut stream, _) = timeout(LIMIT, listener.accept()).await.unwrap().unwrap();
            let (headers, _) = read_request(&mut stream).await;
            assert!(!headers.lines().any(|line| {
                line.split_once(':')
                    .is_some_and(|(name, _)| name.eq_ignore_ascii_case("authorization"))
            }));
            stream.write_all(response).await.unwrap();
            stream.shutdown().await.unwrap();
            let mut byte = [0];
            assert_eq!(
                timeout(LIMIT, stream.read(&mut byte))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
            assert!(
                !handle.is_finished(),
                "HTTP errors must not terminate the worker"
            );
            stop(&shutdown, handle).await;
        }
    }
}
