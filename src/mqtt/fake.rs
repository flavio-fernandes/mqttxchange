//! In-memory transport fixtures for routing, congestion and reconnect tests.
use super::transport::{Egress, Ingress, Message, Qos, TransportError};
use std::{
    collections::VecDeque,
    task::{Context, Poll, Waker},
};

/// Finite, ordered ingress stream.
#[derive(Default)]
pub struct FakeIngress {
    messages: VecDeque<Message>,
}
impl FakeIngress {
    /// Construct a stream ending after the supplied messages.
    pub fn new(messages: impl IntoIterator<Item = Message>) -> Self {
        Self {
            messages: messages.into_iter().collect(),
        }
    }
}
impl Ingress for FakeIngress {
    fn poll_receive(
        &mut self,
        _cx: &mut Context<'_>,
    ) -> Poll<Result<Option<Message>, TransportError>> {
        Poll::Ready(Ok(self.messages.pop_front()))
    }
}

/// Ordered recorder with switchable permanent blocking, failure injection and a
/// bounded `QoS` acknowledgement window. Recorded history is test evidence, not
/// live protocol state; `take_recorded` can drain it between reconnect cycles.
#[derive(Default)]
pub struct FakeEgress {
    recorded: Vec<Message>,
    in_flight: usize,
    window: Option<usize>,
    blocked: bool,
    failures: usize,
    resets: u64,
    waker: Option<Waker>,
}
impl FakeEgress {
    /// Recorder accepting immediately (acknowledgements are immediate).
    #[must_use]
    pub fn recording() -> Self {
        Self::default()
    }
    /// Never accepts until explicitly unblocked.
    #[must_use]
    pub fn blocked() -> Self {
        Self {
            blocked: true,
            ..Self::default()
        }
    }
    /// Fail the next N admissions with a disconnect, then accept normally.
    #[must_use]
    pub fn failing(failures: usize) -> Self {
        Self {
            failures,
            ..Self::default()
        }
    }
    /// Hold `QoS` 1/2 acknowledgements; a full window stops accepting.
    #[must_use]
    pub fn windowed(capacity: usize) -> Self {
        Self {
            window: Some(capacity),
            ..Self::default()
        }
    }
    /// Change blocking state, waking the driver.
    pub fn set_blocked(&mut self, blocked: bool) {
        self.blocked = blocked;
        self.wake();
    }
    /// Inject failures without discarding existing in-flight state.
    pub fn fail_next(&mut self, failures: usize) {
        self.failures = failures;
        self.wake();
    }
    /// Acknowledge all accepted messages and wake the driver.
    pub fn acknowledge_all(&mut self) {
        self.in_flight = 0;
        self.wake();
    }
    /// Accepted messages in original order.
    #[must_use]
    pub fn recorded(&self) -> &[Message] {
        &self.recorded
    }
    /// Remove test history, independently of protocol state.
    pub fn take_recorded(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.recorded)
    }
    /// Live protocol slots, excluding test history.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.in_flight
    }
    /// Clean-session resets observed.
    #[must_use]
    pub fn resets(&self) -> u64 {
        self.resets
    }
    /// Stored wake registrations (always zero or one).
    #[must_use]
    pub fn wake_registrations(&self) -> usize {
        usize::from(self.waker.is_some())
    }
    fn wake(&mut self) {
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }
}
impl Egress for FakeEgress {
    fn poll_publish(
        &mut self,
        cx: &mut Context<'_>,
        message: &Message,
    ) -> Poll<Result<(), TransportError>> {
        if self.failures > 0 {
            self.failures -= 1;
            return Poll::Ready(Err(TransportError::Disconnected));
        }
        if self.blocked
            || (message.qos != Qos::AtMostOnce && self.window.is_some_and(|n| self.in_flight >= n))
        {
            self.waker = Some(cx.waker().clone());
            return Poll::Pending;
        }
        self.recorded.push(message.clone());
        if self.window.is_some() && message.qos != Qos::AtMostOnce {
            self.in_flight += 1;
        }
        Poll::Ready(Ok(()))
    }
    fn reset(&mut self) {
        self.in_flight = 0;
        self.resets = self.resets.saturating_add(1);
        self.wake();
    }
}
