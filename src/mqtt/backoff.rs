//! Independent full-jitter reconnect timing, using monotonic Tokio time.
use std::time::Duration;
use tokio::time::Instant;

/// Exponential ceiling; success alone does not reset a flapping connection.
#[derive(Debug)]
pub struct Backoff {
    ceiling_ms: u64,
    connected: Option<Instant>,
}
impl Default for Backoff {
    fn default() -> Self {
        Self {
            ceiling_ms: 500,
            connected: None,
        }
    }
}
impl Backoff {
    /// Record CONNACK, not merely a TCP connection or an attempted subscription.
    pub fn connected(&mut self, now: Instant) {
        self.connected = Some(now);
    }
    /// Sample uniformly from zero through the current ceiling, then double it.
    /// The injected sampler makes bounds and exact sequences testable.
    pub fn failed(&mut self, now: Instant, sample: impl FnOnce(u64) -> u64) -> Duration {
        if self
            .connected
            .take()
            .is_some_and(|at| now.duration_since(at) >= Duration::from_secs(30))
        {
            self.ceiling_ms = 500;
        }
        let delay = sample(self.ceiling_ms).min(self.ceiling_ms);
        self.ceiling_ms = (self.ceiling_ms * 2).min(60_000);
        Duration::from_millis(delay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn exact_sequence_cap_jitter_and_stability() {
        let mut backoff = Backoff::default();
        let expected = [500, 1000, 2000, 4000, 8000, 16000, 32000, 60000, 60000];
        for ms in expected {
            let delay = backoff.failed(Instant::now(), |cap| cap);
            assert_eq!(delay, Duration::from_millis(ms));
            let before = Instant::now();
            tokio::time::sleep(delay).await;
            assert_eq!(Instant::now() - before, delay);
        }
        backoff.connected(Instant::now());
        tokio::time::advance(Duration::from_secs(29)).await;
        assert_eq!(
            backoff.failed(Instant::now(), |cap| cap).as_millis(),
            60_000
        );
        backoff.connected(Instant::now());
        tokio::time::advance(Duration::from_secs(31)).await;
        assert_eq!(backoff.failed(Instant::now(), |cap| cap).as_millis(), 500);
        backoff.connected(Instant::now());
        tokio::time::advance(Duration::from_secs(30)).await;
        assert_eq!(backoff.failed(Instant::now(), |cap| cap).as_millis(), 500);
        for pick in [0, 1, 250, 500] {
            let mut independent = Backoff::default();
            assert_eq!(
                independent.failed(Instant::now(), |_| pick).as_millis(),
                u128::from(pick)
            );
        }
        for _ in 0..1000 {
            let mut independent = Backoff::default();
            assert!(
                independent.failed(Instant::now(), |cap| rand::random_range(0..=cap))
                    <= Duration::from_millis(500)
            );
        }
        println!(
            "backoff ceilings ms={expected:?}; 29s=60000; 31s=500; 30s=500; jitter=[0,ceiling]"
        );
    }
}
