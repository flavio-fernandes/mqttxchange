//! Throttle and queue syntax, independent of any runtime limiter.
use std::str::FromStr;

use serde::{Deserialize, Deserializer};

use super::duration::{DurationError, Window};

/// Pacing configuration for each direction of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Throttle {
    /// No user-requested pacing.
    #[default]
    Unlimited,
    /// At most `count` tokens in a window.
    Limited {
        /// Positive bucket capacity.
        count: u64,
        /// Positive refill window.
        window: Window,
    },
}

/// Invalid rate expression; never includes the untrusted input.
#[derive(Debug, thiserror::Error)]
pub enum ThrottleError {
    /// The numerator is not a positive integer.
    #[error(
        "expected a positive throttle count in N/duration or N per duration; units: ms, s, m, h"
    )]
    Count,
    /// The denominator is not a supported duration.
    #[error(transparent)]
    Duration(#[from] DurationError),
}

impl FromStr for Throttle {
    type Err = ThrottleError;
    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let text = input.trim().to_ascii_lowercase();
        if matches!(text.as_str(), "none" | "unlimited") {
            return Ok(Self::Unlimited);
        }
        let (count, duration) = text
            .split_once('/')
            .or_else(|| text.split_once(" per "))
            .unwrap_or(("1", &text));
        let count = count
            .trim()
            .parse::<u64>()
            .map_err(|_| ThrottleError::Count)?;
        if count == 0 {
            return Err(ThrottleError::Count);
        }
        Ok(Self::Limited {
            count,
            window: duration.parse()?,
        })
    }
}

impl<'de> Deserialize<'de> for Throttle {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// User queue limit; `none` and `unlimited` both mean no user-set bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Queue {
    /// The runtime safety ceiling still applies.
    #[default]
    Unlimited,
    /// Keep at most this many newest entries.
    Limited(u64),
}

/// Invalid queue size.
#[derive(Debug, thiserror::Error)]
#[error("expected queue: unlimited, none, or a positive integer")]
pub struct QueueError;

impl FromStr for Queue {
    type Err = QueueError;
    fn from_str(input: &str) -> Result<Self, Self::Err> {
        if matches!(
            input.trim().to_ascii_lowercase().as_str(),
            "none" | "unlimited"
        ) {
            return Ok(Self::Unlimited);
        }
        let value = input.trim().parse::<u64>().map_err(|_| QueueError)?;
        if value == 0 {
            return Err(QueueError);
        }
        Ok(Self::Limited(value))
    }
}

impl<'de> Deserialize<'de> for Queue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = yaml_serde::Value::deserialize(deserializer)?;
        match value {
            yaml_serde::Value::String(s) => s.parse().map_err(serde::de::Error::custom),
            yaml_serde::Value::Number(n) => n.to_string().parse().map_err(serde::de::Error::custom),
            _ => Err(serde::de::Error::custom(QueueError)),
        }
    }
}
