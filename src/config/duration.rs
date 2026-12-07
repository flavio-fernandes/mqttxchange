//! Human duration grammar shared by throttle parsing.
use std::{str::FromStr, time::Duration};

/// A positive duration, with nanosecond precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window(pub Duration);

/// Invalid or out-of-range duration, without echoing its input.
#[derive(Debug, thiserror::Error)]
#[error(
    "expected a positive duration; accepted units: ms/msec/msecs/milli/millis/millisecond/milliseconds, s/sec/secs/second/seconds, m/min/mins/minute/minutes, h/hr/hrs/hour/hours"
)]
pub struct DurationError;

impl FromStr for Window {
    type Err = DurationError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let text = input.trim();
        let split = text
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .ok_or(DurationError)?;
        let number = &text[..split];
        let unit = text[split..].trim().to_ascii_lowercase();
        let nanos: u128 = match unit.as_str() {
            "ms" | "msec" | "msecs" | "milli" | "millis" | "millisecond" | "milliseconds" => {
                1_000_000
            }
            "s" | "sec" | "secs" | "second" | "seconds" => 1_000_000_000,
            "m" | "min" | "mins" | "minute" | "minutes" => 60_000_000_000,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3_600_000_000_000,
            _ => return Err(DurationError),
        };
        let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
        if whole.is_empty() || (number.contains('.') && fraction.is_empty()) || fraction.len() > 9 {
            return Err(DurationError);
        }
        let whole = whole.parse::<u128>().map_err(|_| DurationError)?;
        let scale = 10_u128.pow(u32::try_from(fraction.len()).map_err(|_| DurationError)?);
        let fraction = if fraction.is_empty() {
            0
        } else {
            fraction.parse::<u128>().map_err(|_| DurationError)?
        };
        let sub = fraction.checked_mul(nanos).ok_or(DurationError)?;
        if sub % scale != 0 {
            return Err(DurationError);
        }
        let total = whole
            .checked_mul(nanos)
            .and_then(|v| v.checked_add(sub / scale))
            .ok_or(DurationError)?;
        if total == 0 {
            return Err(DurationError);
        }
        let secs = u64::try_from(total / 1_000_000_000).map_err(|_| DurationError)?;
        let subsec = u32::try_from(total % 1_000_000_000).map_err(|_| DurationError)?;
        Ok(Self(Duration::new(secs, subsec)))
    }
}
