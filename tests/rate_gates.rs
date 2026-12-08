//! Deterministic limiter pacing, keep-newest drop selection, ceiling and shedding logs.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use mqttxchange::rate::{
    Direction, GateLabel,
    limiter::Limiter,
    queue::{BoundedQueue, UNBOUNDED_QUEUE_CEILING, UNBOUNDED_WARN_THRESHOLDS},
};
use tokio::time::{Instant, advance};

const MS: Duration = Duration::from_millis(1);

fn label() -> GateLabel {
    GateLabel::new("hub", Direction::Out)
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Capture {
    fn install() -> (Self, tracing::subscriber::DefaultGuard) {
        let capture = Self::default();
        let writer = capture.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .without_time()
            .with_max_level(tracing::Level::TRACE)
            .finish();
        (capture, tracing::subscriber::set_default(subscriber))
    }

    fn lines(&self, needle: &str) -> Vec<String> {
        String::from_utf8(self.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .filter(|line| line.contains(needle))
            .map(str::to_owned)
            .collect()
    }
}

#[tokio::test(start_paused = true)]
async fn pacing_burst_and_refill_cap() {
    let mut limiter = Limiter::new(label(), "10/6s".parse().unwrap());
    let t0 = Instant::now();
    for _ in 0..10 {
        limiter.acquire().await;
    }
    assert_eq!(t0.elapsed(), Duration::ZERO, "burst of 10 is immediate");
    assert_eq!(limiter.try_acquire(Instant::now()), Err(600 * MS));
    limiter.acquire().await;
    let eleventh = t0.elapsed();
    assert!(eleventh >= 600 * MS && eleventh < 602 * MS, "{eleventh:?}");
    limiter.acquire().await;
    let twelfth = t0.elapsed();
    assert!(twelfth >= 1200 * MS && twelfth < 1202 * MS, "{twelfth:?}");
    assert_eq!((limiter.granted(), limiter.throttled_delayed()), (12, 2));

    tokio::time::sleep(Duration::from_secs(3600)).await;
    assert_eq!(
        limiter.available(Instant::now()),
        Some(10),
        "refill caps at N"
    );
    let t1 = Instant::now();
    for _ in 0..10 {
        limiter.acquire().await;
    }
    assert_eq!(t1.elapsed(), Duration::ZERO);
    assert_eq!(
        limiter.try_acquire(Instant::now()),
        Err(600 * MS),
        "no 11th banked"
    );
    limiter.acquire().await;
    let after_idle = t1.elapsed();
    assert!(
        after_idle >= 600 * MS && after_idle < 602 * MS,
        "{after_idle:?}"
    );
    assert_eq!((limiter.granted(), limiter.throttled_delayed()), (23, 3));
}

#[tokio::test(start_paused = true)]
async fn smooth_refill_and_unlimited() {
    let mut limiter = Limiter::new(label(), "3/1s".parse().unwrap());
    let now = Instant::now();
    for _ in 0..3 {
        limiter.try_acquire(now).unwrap();
    }
    assert_eq!(
        limiter.try_acquire(now),
        Err(Duration::from_nanos(333_333_334))
    );
    assert!(
        limiter
            .try_acquire(now + Duration::from_nanos(333_333_333))
            .is_err()
    );
    assert!(
        limiter
            .try_acquire(now + Duration::from_nanos(333_333_334))
            .is_ok()
    );
    assert_eq!(
        limiter.throttled_delayed(),
        0,
        "try_acquire never counts a delay"
    );

    let mut open = Limiter::new(label(), "unlimited".parse().unwrap());
    let t0 = Instant::now();
    for _ in 0..1000 {
        open.acquire().await;
    }
    assert_eq!(t0.elapsed(), Duration::ZERO);
    assert_eq!(
        (open.granted(), open.throttled_delayed(), open.available(t0)),
        (1000, 0, None)
    );
}

struct Case {
    name: &'static str,
    throttle: &'static str,
    queue: &'static str,
    /// Arrival time in ms of message `index + 1`, ascending.
    arrivals: &'static [u64],
    /// (id, delivery ms), in delivery order.
    delivered: &'static [(u32, u64)],
    dropped: &'static [u32],
}

/// The drop-selection contract. Each millisecond: arrivals are pushed first, then
/// the drain takes a token and pops the head while both are available.
const CASES: &[Case] = &[
    Case {
        name: "no limits pass everything",
        throttle: "unlimited",
        queue: "unlimited",
        arrivals: &[0, 0, 0, 5],
        delivered: &[(1, 0), (2, 0), (3, 0), (4, 5)],
        dropped: &[],
    },
    Case {
        name: "burst into a small queue keeps the newest",
        throttle: "unlimited",
        queue: "3",
        arrivals: &[0, 0, 0, 0, 0],
        delivered: &[(3, 0), (4, 0), (5, 0)],
        dropped: &[1, 2],
    },
    Case {
        name: "10/6s burst is capped by queue 5, not by tokens",
        throttle: "10/6s",
        queue: "5",
        arrivals: &[0; 20],
        delivered: &[(16, 0), (17, 0), (18, 0), (19, 0), (20, 0)],
        dropped: &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    },
    Case {
        name: "1/1s with queue 2 paces the two newest",
        throttle: "1/1s",
        queue: "2",
        arrivals: &[0, 0, 0, 0],
        delivered: &[(3, 0), (4, 1000)],
        dropped: &[1, 2],
    },
    Case {
        name: "2/1s spends the burst then paces at 500 ms",
        throttle: "2/1s",
        queue: "2",
        arrivals: &[0, 0, 0, 100, 200, 700],
        delivered: &[(2, 0), (3, 0), (4, 500), (5, 1000), (6, 1500)],
        dropped: &[1],
    },
    Case {
        name: "steady 4x overload sheds the oldest waiting",
        throttle: "1/100ms",
        queue: "3",
        arrivals: &[0, 25, 50, 75, 100, 125, 150, 175, 200, 225, 250, 275],
        delivered: &[(1, 0), (3, 100), (7, 200), (10, 300), (11, 400), (12, 500)],
        dropped: &[2, 4, 5, 6, 8, 9],
    },
    Case {
        name: "queue 1 replaces the waiting message",
        throttle: "1/1s",
        queue: "1",
        arrivals: &[0, 10, 20, 1500],
        delivered: &[(1, 0), (3, 1000), (4, 2000)],
        dropped: &[2],
    },
    Case {
        name: "unlimited queue only delays",
        throttle: "1/1s",
        queue: "unlimited",
        arrivals: &[0, 0, 0, 0, 0],
        delivered: &[(1, 0), (2, 1000), (3, 2000), (4, 3000), (5, 4000)],
        dropped: &[],
    },
];

#[tokio::test(start_paused = true)]
async fn drop_selection_table() {
    for case in CASES {
        let mut limiter = Limiter::new(label(), case.throttle.parse().unwrap());
        let mut queue = BoundedQueue::new(label(), case.queue.parse().unwrap());
        let (mut delivered, mut dropped) = (Vec::new(), Vec::new());
        let end = case.arrivals.last().copied().unwrap_or(0) + 10_000;
        let mut next = 0;
        for ms in 0..=end {
            while case.arrivals.get(next) == Some(&ms) {
                next += 1;
                if let Some(evicted) = queue.push(u32::try_from(next).unwrap()) {
                    assert!(
                        queue.iter().all(|&kept| kept > evicted),
                        "{}: dropped {evicted} while an older one survived",
                        case.name
                    );
                    dropped.push(evicted);
                }
            }
            while !queue.is_empty() && limiter.try_acquire(Instant::now()).is_ok() {
                delivered.push((queue.pop().unwrap(), ms));
            }
            advance(MS).await;
        }
        assert_eq!(
            next,
            case.arrivals.len(),
            "{}: arrivals must ascend",
            case.name
        );
        assert_eq!(
            delivered, case.delivered,
            "{}: delivered set/time/order",
            case.name
        );
        assert_eq!(dropped, case.dropped, "{}: dropped set", case.name);
        assert!(
            delivered.windows(2).all(|w| w[0].0 < w[1].0),
            "{}: reordered",
            case.name
        );
        let mut all: Vec<u32> = delivered
            .iter()
            .map(|d| d.0)
            .chain(dropped.iter().copied())
            .collect();
        all.sort_unstable();
        let expected: Vec<u32> = (1..=u32::try_from(case.arrivals.len()).unwrap()).collect();
        assert_eq!(
            all, expected,
            "{}: every message delivered xor dropped",
            case.name
        );
        let observed = (
            queue.pushed(),
            queue.popped(),
            queue.dropped_queue_full(),
            queue.depth(),
        );
        let counted = (
            u64::try_from(case.arrivals.len()).unwrap(),
            u64::try_from(delivered.len()).unwrap(),
            u64::try_from(dropped.len()).unwrap(),
            0,
        );
        assert_eq!(observed, counted, "{}: counters", case.name);
        assert_eq!(limiter.granted(), counted.1, "{}: granted", case.name);
    }
}

#[tokio::test(start_paused = true)]
async fn unbounded_ceiling_drops_oldest_and_warns_once() {
    let (capture, _guard) = Capture::install();
    let mut queue = BoundedQueue::new(label(), "unlimited".parse().unwrap());
    assert_eq!(queue.capacity(), UNBOUNDED_QUEUE_CEILING);
    for id in 0..UNBOUNDED_QUEUE_CEILING + 5 {
        let evicted = queue.push(id);
        let expect = id.checked_sub(UNBOUNDED_QUEUE_CEILING);
        assert_eq!(evicted, expect);
    }
    assert_eq!(queue.len(), UNBOUNDED_QUEUE_CEILING);
    assert_eq!(queue.front(), Some(&5));
    assert_eq!((queue.dropped_queue_full(), queue.depth()), (5, 1_000_000));
    let growing = capture.lines("unbounded queue growing");
    assert_eq!(
        growing.len(),
        UNBOUNDED_WARN_THRESHOLDS.len(),
        "{growing:#?}"
    );
    for (line, threshold) in growing.iter().zip(UNBOUNDED_WARN_THRESHOLDS) {
        assert!(
            line.contains(" WARN ") && line.contains(&format!("threshold={threshold}")),
            "{line}"
        );
        assert!(line.contains("broker=hub dir=out"), "{line}");
    }
    let ceiling = capture.lines("safety ceiling");
    assert_eq!(ceiling.len(), 1, "one line, not one per push: {ceiling:#?}");
    assert!(ceiling[0].contains("ERROR") && ceiling[0].contains("broker=hub dir=out"));
    assert!(
        ceiling[0].contains("dropped=1 total_dropped=1"),
        "{}",
        ceiling[0]
    );
}

#[tokio::test(start_paused = true)]
async fn shedding_is_loud_and_rate_limited() {
    let (capture, _guard) = Capture::install();
    let mut queue = BoundedQueue::new(label(), "2".parse().unwrap());
    for id in 1..=4 {
        queue.push(id);
    }
    advance(Duration::from_secs(30)).await;
    queue.push(5);
    advance(Duration::from_secs(31)).await;
    queue.push(6);
    assert_eq!(queue.pop(), Some(5));
    assert!(!queue.is_shedding());
    queue.push(7);
    assert_eq!(
        queue.push(8),
        Some(6),
        "a second episode inside the quiet interval"
    );
    assert_eq!(queue.pop(), Some(7));
    advance(Duration::from_secs(10)).await;
    queue.push(9);
    assert_eq!(queue.push(10), Some(8));
    assert!(queue.is_shedding());
    assert_eq!(queue.iter().copied().collect::<Vec<_>>(), [9, 10]);
    assert_eq!(queue.dropped_queue_full(), 6);

    let lines = capture.lines("mqttxchange::rate::queue");
    let expected = [
        (
            "queue full; shedding",
            "dropped=1 total_dropped=1 suppressed_episodes=0",
        ),
        ("queue still full", "dropped=3 total_dropped=4"),
        (
            "shedding stopped",
            "depth=1 dropped=0 total_dropped=4 suppressed_episodes=0",
        ),
        (
            "queue full; shedding",
            "dropped=2 total_dropped=6 suppressed_episodes=1",
        ),
    ];
    assert_eq!(lines.len(), expected.len(), "{lines:#?}");
    for (line, (message, fields)) in lines.iter().zip(expected) {
        assert!(line.contains(" WARN ") && line.contains(message), "{line}");
        assert!(line.contains("broker=hub dir=out capacity=2"), "{line}");
        assert!(line.contains(fields), "{line} lacks {fields}");
    }
}
