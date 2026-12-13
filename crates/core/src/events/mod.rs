//! The change feed: everything the engine tells the front end goes out on one broadcast
//! stream, so every subscriber sees the same events in the same order.

mod feed;

use ferrofetch_shared::EngineEvent;
use tokio::sync::broadcast;

use crate::constants::EVENT_BUFFER;

pub(crate) use feed::Feed;

/// Sending side of the event stream. Cheap to clone; sending with no subscriber is fine.
#[derive(Clone)]
pub(crate) struct EventBus {
    tx: broadcast::Sender<EngineEvent>,
}

impl EventBus {
    pub fn new() -> EventBus {
        let (tx, _) = broadcast::channel(EVENT_BUFFER);
        EventBus { tx }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.tx.subscribe()
    }

    pub fn send(&self, event: EngineEvent) {
        // An error only means nobody is listening right now.
        let _ = self.tx.send(event);
    }
}
