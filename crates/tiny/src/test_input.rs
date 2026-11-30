use std::pin::Pin;
use std::task::{Context, Poll};

use term_input::{Event, Key};
use tokio::sync::{mpsc, oneshot};
use tokio_stream::Stream;

type Input = (Event, oneshot::Sender<()>);

pub(crate) struct TestInput(mpsc::Sender<Input>);

impl TestInput {
    pub(crate) fn new() -> (Self, impl Stream<Item = std::io::Result<Event>> + Unpin) {
        let (sender, receiver) = mpsc::channel(1);
        (
            Self(sender),
            InputStream {
                receiver,
                handled: None,
            },
        )
    }

    pub(crate) async fn send(&self, event: Event) {
        let (handled, done) = oneshot::channel();
        self.0.send((event, handled)).await.unwrap();
        done.await.unwrap();
    }

    pub(crate) async fn press(&self, key: Key) {
        self.send(Event::Key(key)).await;
    }
}

struct InputStream {
    receiver: mpsc::Receiver<Input>,
    handled: Option<oneshot::Sender<()>>,
}

impl Stream for InputStream {
    type Item = std::io::Result<Event>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        // The TUI polls for the next event after handling and drawing the previous one.
        if let Some(handled) = self.handled.take() {
            let _ = handled.send(());
        }
        match std::task::ready!(self.receiver.poll_recv(cx)) {
            Some((event, handled)) => {
                self.handled = Some(handled);
                Poll::Ready(Some(Ok(event)))
            }
            None => Poll::Ready(None),
        }
    }
}
