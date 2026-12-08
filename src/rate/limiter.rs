//! Token bucket on the monotonic tokio clock.
//!
//! Capacity `N`, refilled smoothly at `N / window`: `10/6s` grants up to 10 at
//! once, then one more every 600 ms. Arithmetic is exact integer nanoseconds, so
//! no rate drifts through rounding, and [`tokio::time::Instant`] means a wall
//! clock step can neither grant nor withhold tokens.
use std::time::Duration;

use tokio::time::Instant;

use super::GateLabel;
use crate::config::throttle::Throttle;

const NANOS_PER_SEC: u128 = 1_000_000_000;

/// Pacing for one direction of one session.
#[derive(Debug)]
pub struct Limiter {
    label: GateLabel,
    bucket: Option<Bucket>,
    granted: u64,
    throttled_delayed: u64,
}

/// Credit is counted in units where one token costs `cost` (the window in
/// nanoseconds) and every elapsed nanosecond adds `rate` (the count `N`).
#[derive(Debug, Clone)]
struct Bucket {
    credit: u128,
    capacity: u128,
    cost: u128,
    rate: u128,
    updated: Instant,
}

impl Bucket {
    fn new(count: u64, window: Duration, now: Instant) -> Self {
        let rate = u128::from(count).max(1);
        let cost = window.as_nanos().max(1);
        let capacity = cost.saturating_mul(rate);
        Self {
            credit: capacity,
            capacity,
            cost,
            rate,
            updated: now,
        }
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.updated).as_nanos();
        self.credit = self
            .credit
            .saturating_add(elapsed.saturating_mul(self.rate))
            .min(self.capacity);
        self.updated = self.updated.max(now);
    }

    fn try_take(&mut self, now: Instant) -> Result<(), Duration> {
        self.refill(now);
        if self.credit >= self.cost {
            self.credit -= self.cost;
            return Ok(());
        }
        Err(from_nanos((self.cost - self.credit).div_ceil(self.rate)))
    }

    fn tokens(&self) -> u64 {
        u64::try_from(self.credit / self.cost).unwrap_or(u64::MAX)
    }
}

fn from_nanos(nanos: u128) -> Duration {
    let secs = u64::try_from(nanos / NANOS_PER_SEC).unwrap_or(u64::MAX);
    let sub = u32::try_from(nanos % NANOS_PER_SEC).unwrap_or(0);
    Duration::new(secs, sub)
}

impl Limiter {
    /// A full bucket for `throttle`, starting now; `Unlimited` grants every request.
    #[must_use]
    pub fn new(label: GateLabel, throttle: Throttle) -> Self {
        let bucket = match throttle {
            Throttle::Unlimited => None,
            Throttle::Limited { count, window } => {
                Some(Bucket::new(count, window.0, Instant::now()))
            }
        };
        Self {
            label,
            bucket,
            granted: 0,
            throttled_delayed: 0,
        }
    }

    /// Take one token at `now` if one is available.
    ///
    /// Never waits and never counts a delay; [`Limiter::acquire`] is the waiting form.
    ///
    /// # Errors
    ///
    /// When the bucket is empty, returns how long until the next token refills.
    pub fn try_acquire(&mut self, now: Instant) -> Result<(), Duration> {
        if let Some(bucket) = &mut self.bucket {
            bucket.try_take(now)?;
        }
        self.granted = self.granted.saturating_add(1);
        Ok(())
    }

    /// Wait until a token is available and take it.
    ///
    /// Counts one `throttled_delayed` per call that had to wait at all. Cancel
    /// safe: a token is only taken in the same synchronous step that returns.
    pub async fn acquire(&mut self) {
        let mut delayed = false;
        loop {
            match self.try_acquire(Instant::now()) {
                Ok(()) => return,
                Err(wait) => {
                    if !delayed {
                        delayed = true;
                        self.throttled_delayed = self.throttled_delayed.saturating_add(1);
                        tracing::trace!(
                            broker = %self.label.broker,
                            dir = %self.label.dir,
                            wait_ms = wait.as_millis(),
                            "token bucket empty; delaying"
                        );
                    }
                    tokio::time::sleep(wait).await;
                }
            }
        }
    }

    /// Whole tokens available at `now`, or `None` when unlimited.
    #[must_use]
    pub fn available(&self, now: Instant) -> Option<u64> {
        self.bucket.as_ref().map(|bucket| {
            let mut bucket = bucket.clone();
            bucket.refill(now);
            bucket.tokens()
        })
    }

    /// Whether this limiter paces at all.
    #[must_use]
    pub fn is_unlimited(&self) -> bool {
        self.bucket.is_none()
    }

    /// Tokens granted so far.
    #[must_use]
    pub fn granted(&self) -> u64 {
        self.granted
    }

    /// Calls to [`Limiter::acquire`] that had to wait for a token.
    #[must_use]
    pub fn throttled_delayed(&self) -> u64 {
        self.throttled_delayed
    }

    /// The broker and direction this limiter paces.
    #[must_use]
    pub fn label(&self) -> &GateLabel {
        &self.label
    }
}
