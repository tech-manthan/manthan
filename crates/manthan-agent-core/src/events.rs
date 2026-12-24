//! Event fan-out: one sequence per thread, every subscriber gets every event in `seq` order.

use std::sync::{Arc, Mutex, PoisonError};

use futures::stream::BoxStream;
use manthan_agent_protocol::{Clock, Event, EventEnvelope, ThreadId};
use tokio::sync::broadcast;

/// Events a subscriber may fall behind by before it skips ahead with a warning.
const CAPACITY: usize = 4_096;

struct Seq {
    next: u64,
    /// `ThreadStarted`, held back until the first subscriber or the first other event, so
    /// that a client subscribing right after `start_thread` still sees it as `seq` 0.
    pending_start: Option<Event>,
}

/// Numbers events and broadcasts them.
pub(crate) struct Emitter {
    thread_id: ThreadId,
    clock: Arc<dyn Clock>,
    sender: broadcast::Sender<EventEnvelope>,
    seq: Mutex<Seq>,
}

impl Emitter {
    pub(crate) fn new(thread_id: ThreadId, clock: Arc<dyn Clock>, started: Event) -> Self {
        Self {
            thread_id,
            clock,
            sender: broadcast::Sender::new(CAPACITY),
            seq: Mutex::new(Seq {
                next: 0,
                pending_start: Some(started),
            }),
        }
    }

    fn send(&self, seq: &mut Seq, event: Event) {
        let envelope = EventEnvelope {
            thread_id: self.thread_id,
            seq: seq.next,
            at: self.clock.now(),
            event,
        };
        seq.next += 1;
        // No subscriber is fine: events are for display; the transcript is the record.
        let _ = self.sender.send(envelope);
    }

    /// Emits `event` (after the held-back `ThreadStarted`, if still pending).
    pub(crate) fn emit(&self, event: Event) {
        let mut seq = self.seq.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(start) = seq.pending_start.take() {
            self.send(&mut seq, start);
        }
        self.send(&mut seq, event);
    }

    /// Events from now on. A subscriber that falls more than [`CAPACITY`] events behind gets a
    /// `Warning` (with the `seq` of the last event it saw) and continues from the oldest
    /// event still buffered.
    pub(crate) fn subscribe(&self) -> BoxStream<'static, EventEnvelope> {
        let rx = self.sender.subscribe();
        {
            let mut seq = self.seq.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(start) = seq.pending_start.take() {
                self.send(&mut seq, start);
            }
        }
        let thread_id = self.thread_id;
        let clock = Arc::clone(&self.clock);
        let state = (rx, 0u64);
        Box::pin(futures::stream::unfold(state, move |(mut rx, last)| {
            let clock = Arc::clone(&clock);
            async move {
                match rx.recv().await {
                    Ok(event) => {
                        let seq = event.seq;
                        Some((event, (rx, seq)))
                    }
                    Err(broadcast::error::RecvError::Lagged(missed)) => Some((
                        EventEnvelope {
                            thread_id,
                            seq: last,
                            at: clock.now(),
                            event: Event::Warning {
                                message: format!(
                                    "this client fell behind and missed {missed} events"
                                ),
                            },
                        },
                        (rx, last),
                    )),
                    Err(broadcast::error::RecvError::Closed) => None,
                }
            }
        }))
    }
}
