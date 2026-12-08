//! Thin session owner; routing policy remains entirely in the C4 router.
use super::{
    session::{MqttSession, SessionError},
    transport::{Egress, Ingress},
};
use crate::{
    config::Snapshot,
    route::router::{Router, RouterError},
};
use std::{
    future::{Future, poll_fn},
    task::{Context, Poll},
    time::Duration,
};

/// Local setup errors; network failures never escape the running service.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    /// Invalid routing plan.
    #[error(transparent)]
    Router(#[from] RouterError),
    /// Invalid local TLS material.
    #[error(transparent)]
    Session(#[from] SessionError),
}
/// Owns exactly one transport per planned session and the unchanged router.
pub struct Runtime {
    router: Router,
    sessions: Vec<MqttSession>,
    next_id: u64,
}
impl Runtime {
    /// Build without connecting; an all-brokers-down configuration starts normally.
    /// # Errors
    /// Invalid plan or local TLS configuration.
    pub fn new(snapshot: &Snapshot, instance: &str) -> Result<Self, RuntimeError> {
        let router = Router::new(snapshot, instance, None)?;
        let sessions = router
            .plan()
            .sessions
            .iter()
            .map(|s| MqttSession::new(&snapshot.brokers[s.broker_index], s))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            router,
            sessions,
            next_id: 0,
        })
    }
    /// Counters from the single routing registry.
    #[must_use]
    pub fn router(&self) -> &Router {
        &self.router
    }
    /// Bounded network and router work, with token deadline for the owner.
    /// # Errors
    /// Internal plan/transport mismatch (not broker availability).
    pub fn poll(&mut self, cx: &mut Context<'_>) -> Result<Option<Duration>, RouterError> {
        for (index, session) in self.sessions.iter_mut().enumerate() {
            for _ in 0..64 {
                let result = session.poll_receive(cx);
                if session.ready() {
                    self.router.connected(index)?;
                }
                match result {
                    Poll::Ready(Ok(Some(message))) => {
                        self.router.receive(index, self.next_id, message)?;
                        self.next_id = self.next_id.wrapping_add(1);
                        cx.waker().wake_by_ref();
                    }
                    Poll::Ready(Err(_)) => {
                        self.router.disconnected(index, session)?;
                        break;
                    }
                    _ => break,
                }
            }
        }
        let mut transports: Vec<&mut dyn Egress> = self
            .sessions
            .iter_mut()
            .map(|s| s as &mut dyn Egress)
            .collect();
        Ok(self.router.drive(&mut transports, cx)?.next_poll)
    }
    /// Drive until cancelled by dropping the future. Signal/drain policy belongs
    /// to the lifecycle owner; this loop never exits for a broker failure.
    /// # Errors
    /// Internal plan/transport mismatch.
    pub async fn run(&mut self) -> Result<(), RouterError> {
        let mut timer = Box::pin(tokio::time::sleep(Duration::ZERO));
        poll_fn(|cx| {
            let expired = timer.as_mut().poll(cx).is_ready();
            match self.poll(cx) {
                Err(error) => Poll::Ready(Err(error)),
                Ok(delay) => {
                    let deadline =
                        tokio::time::Instant::now() + delay.unwrap_or(Duration::from_secs(3600));
                    if expired || deadline < timer.deadline() {
                        timer.as_mut().reset(deadline);
                    }
                    let _ = timer.as_mut().poll(cx);
                    Poll::Pending
                }
            }
        })
        .await
    }
}
