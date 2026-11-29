//! Painted focus history for clients that react to tab changes.
use libtiny_common::MsgSource;
use tokio::sync::mpsc;

#[derive(Default)]
pub(crate) struct FocusHistory {
    source: Option<MsgSource>,
    revision: u64,
    subscribers: Vec<mpsc::UnboundedSender<MsgSource>>,
}

impl FocusHistory {
    pub(crate) fn observe(&mut self, source: MsgSource) {
        if self.source.as_ref() != Some(&source) {
            self.revision = self.revision.wrapping_add(1);
            self.subscribers
                .retain(|subscriber| subscriber.send(source.clone()).is_ok());
            self.source = Some(source);
        }
    }

    pub(crate) fn subscribe(&mut self) -> mpsc::UnboundedReceiver<MsgSource> {
        let (send, receive) = mpsc::unbounded_channel();
        self.subscribers
            .retain(|subscriber| !subscriber.is_closed());
        self.subscribers.push(send);
        receive
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }
}
