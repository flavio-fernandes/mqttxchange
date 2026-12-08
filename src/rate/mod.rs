//! Per-direction pacing primitives: a token-bucket [`limiter::Limiter`] and a
//! keep-newest [`queue::BoundedQueue`]. Neither performs I/O; the router wires them.
use std::fmt;

pub mod limiter;
pub mod queue;

/// Which flow of a session a gate paces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Messages received from the broker, before the router sees them.
    In,
    /// Messages about to be published to the broker.
    Out,
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::In => "in",
            Self::Out => "out",
        })
    }
}

/// Identity a gate logs under: the broker entry name and the direction.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GateLabel {
    /// Broker entry name from `brokers.yaml`.
    pub broker: String,
    /// Direction of the flow this gate paces.
    pub dir: Direction,
}

impl GateLabel {
    /// Label for `broker`'s `dir` flow.
    #[must_use]
    pub fn new(broker: impl Into<String>, dir: Direction) -> Self {
        Self {
            broker: broker.into(),
            dir,
        }
    }
}
