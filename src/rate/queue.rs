//! Keep-newest bounded FIFO. Pushing to a full queue evicts the oldest entry;
//! nothing here ever waits for space, so egress pressure cannot reach ingress.
use std::{collections::VecDeque, time::Duration};

use tokio::time::Instant;

use super::GateLabel;
use crate::config::throttle::Queue;

/// Hard ceiling for a queue configured `unlimited`; beyond it, oldest entries drop.
pub const UNBOUNDED_QUEUE_CEILING: usize = 1_000_000;

/// Depths at which an `unlimited` queue warns once on the way up. A threshold
/// re-arms after the depth falls below half of it.
pub const UNBOUNDED_WARN_THRESHOLDS: [usize; 4] = [10_000, 100_000, 250_000, 500_000];

/// Minimum spacing between shedding-started lines; episodes inside it are summarized later.
pub const SHED_WARN_MIN_INTERVAL: Duration = Duration::from_secs(10);

/// While a queue keeps shedding, it repeats a line at most this often.
pub const SHED_REMINDER_INTERVAL: Duration = Duration::from_secs(60);

/// Rate-limited shedding announcements.
#[derive(Debug, Default)]
struct ShedLog {
    shedding: bool,
    announced: bool,
    last_line: Option<Instant>,
    drops_since_line: u64,
    suppressed_episodes: u64,
}

#[derive(Clone, Copy)]
enum Line {
    Started,
    Still,
    Stopped,
}

/// Bounded keep-newest FIFO for one direction of one session.
#[derive(Debug)]
pub struct BoundedQueue<T> {
    label: GateLabel,
    items: VecDeque<T>,
    capacity: usize,
    unbounded: bool,
    pushed: u64,
    popped: u64,
    dropped_queue_full: u64,
    next_threshold: usize,
    log: ShedLog,
}

impl<T> BoundedQueue<T> {
    /// An empty queue holding at most the `queue` setting, or
    /// [`UNBOUNDED_QUEUE_CEILING`] when it is `unlimited`.
    #[must_use]
    pub fn new(label: GateLabel, queue: Queue) -> Self {
        let (capacity, unbounded) = match queue {
            Queue::Unlimited => (UNBOUNDED_QUEUE_CEILING, true),
            Queue::Limited(n) => (usize::try_from(n).unwrap_or(usize::MAX).max(1), false),
        };
        Self {
            label,
            items: VecDeque::new(),
            capacity,
            unbounded,
            pushed: 0,
            popped: 0,
            dropped_queue_full: 0,
            next_threshold: 0,
            log: ShedLog::default(),
        }
    }

    /// Append `item`; if the queue was full, evict and return the oldest entry.
    ///
    /// Never blocks. The returned entry lets the caller attribute the drop.
    pub fn push(&mut self, item: T) -> Option<T> {
        self.pushed = self.pushed.saturating_add(1);
        let evicted = if self.items.len() >= self.capacity {
            self.items.pop_front()
        } else {
            None
        };
        self.items.push_back(item);
        if evicted.is_some() {
            self.dropped_queue_full = self.dropped_queue_full.saturating_add(1);
            self.on_drop(Instant::now());
        } else if self.unbounded {
            self.warn_thresholds();
        }
        evicted
    }

    /// Remove and return the oldest entry.
    ///
    /// Shedding counts as stopped once a pop leaves the queue at or below half capacity.
    pub fn pop(&mut self) -> Option<T> {
        let item = self.items.pop_front()?;
        self.popped = self.popped.saturating_add(1);
        if self.log.shedding && self.items.len() <= self.capacity / 2 {
            self.on_recovered(Instant::now());
        }
        while self.next_threshold > 0
            && self.items.len() < UNBOUNDED_WARN_THRESHOLDS[self.next_threshold - 1] / 2
        {
            self.next_threshold -= 1;
        }
        Some(item)
    }

    /// The oldest entry, if any.
    #[must_use]
    pub fn front(&self) -> Option<&T> {
        self.items.front()
    }

    /// Entries from oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.items.iter()
    }

    /// Number of entries held.
    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.items.iter_mut()
    }

    /// Resize in place, returning evicted oldest entries for attribution.
    pub fn resize(&mut self, policy: Queue) -> Vec<T> {
        let replacement = Self::new(self.label.clone(), policy);
        self.capacity = replacement.capacity;
        self.unbounded = replacement.unbounded;
        let mut dropped = Vec::new();
        while self.items.len() > self.capacity {
            if let Some(item) = self.items.pop_front() {
                dropped.push(item);
                self.dropped_queue_full = self.dropped_queue_full.saturating_add(1);
                self.on_drop(Instant::now());
            }
        }
        dropped
    }

    /// Number of entries held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the queue holds nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Maximum entries held before the oldest drops.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Whether this queue was configured `unlimited` (and so bounded by the ceiling).
    #[must_use]
    pub fn is_unbounded(&self) -> bool {
        self.unbounded
    }

    /// Whether the queue is in a shedding episode.
    #[must_use]
    pub fn is_shedding(&self) -> bool {
        self.log.shedding
    }

    /// Current depth, for the `current_queue_depth` counter.
    #[must_use]
    pub fn depth(&self) -> u64 {
        u64::try_from(self.items.len()).unwrap_or(u64::MAX)
    }

    /// Entries evicted because the queue was full.
    #[must_use]
    pub fn dropped_queue_full(&self) -> u64 {
        self.dropped_queue_full
    }

    /// Entries ever pushed, including those later dropped.
    #[must_use]
    pub fn pushed(&self) -> u64 {
        self.pushed
    }

    /// Entries ever popped.
    #[must_use]
    pub fn popped(&self) -> u64 {
        self.popped
    }

    /// The broker and direction this queue serves.
    #[must_use]
    pub fn label(&self) -> &GateLabel {
        &self.label
    }

    fn on_drop(&mut self, now: Instant) {
        let log = &mut self.log;
        log.drops_since_line = log.drops_since_line.saturating_add(1);
        if !log.shedding {
            log.shedding = true;
            log.announced = false;
        }
        let since = log.last_line.map(|at| now.saturating_duration_since(at));
        if !log.announced {
            if since.is_none_or(|gap| gap >= SHED_WARN_MIN_INTERVAL) {
                log.announced = true;
                self.emit(Line::Started, now);
            }
        } else if since.is_none_or(|gap| gap >= SHED_REMINDER_INTERVAL) {
            self.emit(Line::Still, now);
        }
    }

    fn on_recovered(&mut self, now: Instant) {
        self.log.shedding = false;
        if self.log.announced {
            self.emit(Line::Stopped, now);
        } else {
            self.log.suppressed_episodes = self.log.suppressed_episodes.saturating_add(1);
        }
    }

    fn emit(&mut self, line: Line, now: Instant) {
        let (broker, dir) = (&self.label.broker, self.label.dir);
        let (dropped, suppressed, total, capacity, depth) = (
            self.log.drops_since_line,
            self.log.suppressed_episodes,
            self.dropped_queue_full,
            self.capacity,
            self.items.len(),
        );
        match (line, self.unbounded) {
            (Line::Started, false) => {
                tracing::warn!(%broker, %dir, capacity, dropped, total_dropped = total, suppressed_episodes = suppressed, "queue full; shedding oldest messages, newest kept; raise queue or relax throttle");
            }
            (Line::Started, true) => {
                tracing::error!(%broker, %dir, capacity, dropped, total_dropped = total, suppressed_episodes = suppressed, "unbounded queue reached its safety ceiling; shedding oldest messages, newest kept; the destination is not keeping up");
            }
            (Line::Still, false) => {
                tracing::warn!(%broker, %dir, capacity, dropped, total_dropped = total, "queue still full; still shedding oldest messages");
            }
            (Line::Still, true) => {
                tracing::error!(%broker, %dir, capacity, dropped, total_dropped = total, "unbounded queue still at its safety ceiling; still shedding oldest messages");
            }
            (Line::Stopped, _) => {
                tracing::warn!(%broker, %dir, capacity, depth, dropped, total_dropped = total, suppressed_episodes = suppressed, "queue shedding stopped; backlog at or below half capacity");
            }
        }
        self.log.last_line = Some(now);
        self.log.drops_since_line = 0;
        self.log.suppressed_episodes = 0;
    }

    fn warn_thresholds(&mut self) {
        let depth = self.items.len();
        while let Some(&threshold) = UNBOUNDED_WARN_THRESHOLDS.get(self.next_threshold) {
            if depth < threshold {
                break;
            }
            self.next_threshold += 1;
            tracing::warn!(
                broker = %self.label.broker,
                dir = %self.label.dir,
                depth,
                threshold,
                ceiling = UNBOUNDED_QUEUE_CEILING,
                "unbounded queue growing; the destination is not keeping up"
            );
        }
    }
}
