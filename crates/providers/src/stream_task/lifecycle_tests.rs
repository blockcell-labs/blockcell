//! Observe the peer socket, rather than equating an abort request with cleanup.
use crate::{AnthropicProvider, OllamaProvider, OpenAIProvider, OpenAIResponsesProvider, Provider};
use blockcell_core::types::{ChatMessage, StreamChunk};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn cancellation_closes_connection(kind: &str, close: bool) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let url = format!("http://{address}");
    let first = match kind {
        "openai" | "gemini" => "data: {\"choices\":[{\"delta\":{\"content\":\"probe\"}}]}\n\n",
        "responses" => "data: {\"type\":\"response.output_text.delta\",\"delta\":\"probe\"}\n\n",
        "anthropic" => "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"probe\"}}\n\n",
        "ollama" => "{\"model\":\"fixture\",\"message\":{\"role\":\"assistant\",\"content\":\"probe\"},\"done\":false}\n",
        _ => unreachable!(),
    };
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        loop {
            let count = socket.read(&mut buffer).await.unwrap();
            assert_ne!(count, 0, "client closed before sending the request");
            request.extend_from_slice(&buffer[..count]);
            assert!(request.len() < 64 * 1024);
            if let Some(end) = request.windows(4).position(|v| v == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&request[..end]);
                let length: usize = headers
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse().unwrap())
                    })
                    .unwrap();
                if request.len() >= end + 4 + length {
                    break;
                }
            }
        }
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n").await.unwrap();
        socket
            .write_all(format!("{:x}\r\n{first}\r\n", first.len()).as_bytes())
            .await
            .unwrap();
        // Never send a terminal chunk, release gate, or idle timeout. Only the
        // consumer's cancellation can release this live response connection.
        let count = tokio::time::timeout(Duration::from_secs(3), socket.read(&mut buffer))
            .await
            .expect("provider retained the live HTTP connection after cancellation");
        match count {
            Ok(0) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) => {}
            other => panic!("expected peer disconnect, got {other:?}"),
        }
    });
    let provider: Box<dyn Provider> = match kind {
        "openai" => {
            Box::new(OpenAIProvider::new("fixture", Some(&url), "fixture", 64, 0.0).unwrap())
        }
        "responses" => Box::new(
            OpenAIResponsesProvider::new("fixture", Some(&url), "fixture", 64, 0.0).unwrap(),
        ),
        "anthropic" => {
            Box::new(AnthropicProvider::new("fixture", Some(&url), "fixture", 64, 0.0).unwrap())
        }
        "gemini" => crate::gemini_compat_tests::local_provider(&url),
        "ollama" => Box::new(OllamaProvider::new(Some(&url), "fixture", 64, 0.0).unwrap()),
        _ => unreachable!(),
    };
    let mut receiver = tokio::time::timeout(
        Duration::from_secs(3),
        provider.chat_stream(&[ChatMessage::user("lifecycle probe")], &[]),
    )
    .await
    .unwrap()
    .unwrap();
    // Keep the provider/client itself alive: destroying it is not the reason
    // the connection closes. Verify the real parser consumed the live body.
    let chunk = tokio::time::timeout(Duration::from_secs(3), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(chunk, StreamChunk::TextDelta { delta } if delta == "probe"));
    if close {
        receiver.close();
        assert!(
            tokio::time::timeout(Duration::from_secs(3), receiver.recv())
                .await
                .unwrap()
                .is_none()
        );
    } else {
        drop(receiver);
    }
    tokio::time::timeout(Duration::from_secs(4), server)
        .await
        .unwrap()
        .unwrap();
    drop(provider);
    // The listener has also been joined and destroyed.
    let rebound = tokio::net::TcpListener::bind(address).await.unwrap();
    drop(rebound);
}

macro_rules! cases {
    ($($name:ident => ($kind:literal, $close:literal)),* $(,)?) => {$ (
        #[tokio::test]
        async fn $name() { cancellation_closes_connection($kind, $close).await; }
    )*};
}

cases! {
    openai_drop_disconnects => ("openai", false),
    openai_close_disconnects => ("openai", true),
    responses_drop_disconnects => ("responses", false),
    responses_close_disconnects => ("responses", true),
    anthropic_drop_disconnects => ("anthropic", false),
    anthropic_close_disconnects => ("anthropic", true),
    gemini_drop_disconnects => ("gemini", false),
    gemini_close_disconnects => ("gemini", true),
    ollama_drop_disconnects => ("ollama", false),
    ollama_close_disconnects => ("ollama", true),
}

#[tokio::test]
async fn blocking_work_requires_cooperative_release_and_actual_join() {
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = done.clone();
    let worker = tokio::task::spawn_blocking(move || {
        started_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        observed.store(true, std::sync::atomic::Ordering::SeqCst);
        7
    });
    started_rx.await.unwrap();
    worker.abort();
    tokio::task::yield_now().await;
    assert!(!done.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        !worker.is_finished(),
        "abort is not a join of running synchronous work"
    );
    release_tx.send(()).unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), worker)
            .await
            .unwrap()
            .unwrap(),
        7
    );
    assert!(done.load(std::sync::atomic::Ordering::SeqCst));
}
