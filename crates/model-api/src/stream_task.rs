use std::future::Future;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

#[doc(hidden)]
pub fn spawn_stream<T: Send + 'static>(
    closed_sender: mpsc::Sender<T>,
    producer: impl Future<Output = ()> + Send + 'static,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        tokio::select! {
            biased;
            _ = closed_sender.closed() => {}
            _ = producer => {}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::spawn_stream;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use std::time::Duration;
    use tokio::sync::{mpsc, oneshot};
    use tokio::task::JoinHandle;

    struct DropEvent(Option<oneshot::Sender<()>>);

    impl Drop for DropEvent {
        fn drop(&mut self) {
            if let Some(sender) = self.0.take() {
                let _ = sender.send(());
            }
        }
    }

    struct BlockedInput {
        entered: Option<oneshot::Sender<()>>,
        _drop: DropEvent,
    }

    impl Future for BlockedInput {
        type Output = ();

        fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Self::Output> {
            if let Some(sender) = self.entered.take() {
                let _ = sender.send(());
            }
            Poll::Pending
        }
    }

    fn blocked_input() -> (BlockedInput, oneshot::Receiver<()>, oneshot::Receiver<()>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (dropped_tx, dropped_rx) = oneshot::channel();
        (
            BlockedInput {
                entered: Some(entered_tx),
                _drop: DropEvent(Some(dropped_tx)),
            },
            entered_rx,
            dropped_rx,
        )
    }

    async fn event(receiver: oneshot::Receiver<()>) {
        tokio::time::timeout(Duration::from_secs(2), receiver)
            .await
            .expect("stream lifecycle event timed out")
            .expect("stream lifecycle event was not sent");
    }

    async fn joined(task: JoinHandle<()>) {
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("stream producer did not finish")
            .expect("stream producer panicked");
    }

    #[tokio::test]
    async fn receiver_drop_destroys_producer_while_input_is_pending() {
        let (tx, rx) = mpsc::channel::<u8>(1);
        let (input, entered, dropped) = blocked_input();
        let task = spawn_stream(tx.clone(), async move {
            input.await;
            drop(tx);
        });
        event(entered).await;
        drop(rx);
        event(dropped).await;
        joined(task).await;
    }

    #[tokio::test]
    async fn receiver_close_destroys_producer_without_waiting_for_more_input() {
        let (tx, mut rx) = mpsc::channel::<u8>(1);
        let (input, entered, dropped) = blocked_input();
        let task = spawn_stream(tx.clone(), async move {
            input.await;
            drop(tx);
        });
        event(entered).await;
        rx.close();
        event(dropped).await;
        joined(task).await;
        assert_eq!(rx.recv().await, None);
    }

    #[tokio::test]
    async fn already_dropped_receiver_discards_unpolled_producer() {
        let (tx, rx) = mpsc::channel::<u8>(1);
        let (input, entered, dropped) = blocked_input();
        drop(rx);
        let task = spawn_stream(tx.clone(), async move {
            input.await;
            drop(tx);
        });
        event(dropped).await;
        joined(task).await;
        assert!(entered.await.is_err());
    }

    #[tokio::test]
    async fn normal_completion_preserves_chunks_and_closes_the_channel() {
        let (tx, mut rx) = mpsc::channel(1);
        let task = spawn_stream(tx.clone(), async move {
            for value in [1_u8, 2, 3] {
                tx.send(value).await.unwrap();
            }
        });
        for expected in [1_u8, 2, 3] {
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), rx.recv())
                    .await
                    .unwrap(),
                Some(expected)
            );
        }
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap(),
            None
        );
        joined(task).await;
    }

    #[tokio::test]
    async fn close_cancels_backpressured_send_and_preserves_queued_chunks() {
        let (tx, mut rx) = mpsc::channel(1);
        tx.try_send(1_u8).unwrap();
        let (entered_tx, entered_rx) = oneshot::channel();
        let (dropped_tx, dropped_rx) = oneshot::channel();
        let guard = DropEvent(Some(dropped_tx));
        let task = spawn_stream(tx.clone(), async move {
            let _guard = guard;
            entered_tx.send(()).unwrap();
            let _ = tx.send(2_u8).await;
            std::future::pending::<()>().await;
        });
        event(entered_rx).await;
        rx.close();
        event(dropped_rx).await;
        joined(task).await;
        assert_eq!(rx.recv().await, Some(1));
        assert_eq!(rx.recv().await, None);
    }

    #[tokio::test]
    async fn downstream_drop_cancels_a_relay_and_its_blocked_upstream() {
        let (upstream_tx, mut upstream_rx) = mpsc::channel::<u8>(1);
        let (input, entered, dropped) = blocked_input();
        let upstream = spawn_stream(upstream_tx.clone(), async move {
            input.await;
            drop(upstream_tx);
        });
        let (downstream_tx, downstream_rx) = mpsc::channel(1);
        let relay = spawn_stream(downstream_tx.clone(), async move {
            while let Some(value) = upstream_rx.recv().await {
                if downstream_tx.send(value).await.is_err() {
                    return;
                }
            }
        });
        event(entered).await;
        drop(downstream_rx);
        joined(relay).await;
        event(dropped).await;
        joined(upstream).await;
    }
}
