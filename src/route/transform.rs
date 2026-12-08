//! Byte-preserving prefix transform with the MQTT retained-delete carve-out.
use crate::{config::rules::Rule, mqtt::transport::Message};

/// MQTT UTF-8 topic length maximum in bytes, not Unicode scalar values.
pub const MQTT_TOPIC_LIMIT: usize = 65_535;

/// Immutable per-rule transform, usable by the router and offline explain tools.
#[derive(Debug)]
pub struct Transform {
    prefix: Vec<u8>,
    topic_prefix: String,
    topic_limit: usize,
}

/// A rewritten topic exceeded the configured or protocol bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "rewritten topic is {bytes} bytes; limit is {limit}; shorten topic_prefix or remove the routing cycle"
)]
pub struct TopicTooLong {
    /// Resulting UTF-8 byte count.
    pub bytes: usize,
    /// Effective bound, never exceeding the MQTT maximum.
    pub limit: usize,
}

/// Successful transformation and accounting metadata.
pub struct Transformed {
    /// Publish to the destination.
    pub message: Message,
    /// A nonempty payload prefix was suppressed for a retained delete.
    pub prefix_suppressed: bool,
}
impl Transform {
    /// Configure the cap; values above the MQTT limit are clamped to that limit.
    #[must_use]
    pub fn new(rule: &Rule, topic_limit: usize) -> Self {
        Self {
            prefix: rule.prefix.as_bytes().to_vec(),
            topic_prefix: rule.topic_prefix.clone(),
            topic_limit: topic_limit.min(MQTT_TOPIC_LIMIT),
        }
    }
    /// Rewrite a publish without altering `QoS` or retain.
    ///
    /// # Errors
    /// Returns the resulting length and limit before allocating an oversized topic.
    pub fn apply(&self, input: &Message) -> Result<Transformed, TopicTooLong> {
        let bytes = self.topic_prefix.len().saturating_add(input.topic.len());
        if bytes > self.topic_limit {
            return Err(TopicTooLong {
                bytes,
                limit: self.topic_limit,
            });
        }
        let clear = input.retain && input.payload.is_empty();
        let mut payload = if clear {
            Vec::new()
        } else {
            self.prefix.clone()
        };
        payload.extend_from_slice(&input.payload);
        Ok(Transformed {
            message: Message {
                topic: format!("{}{}", self.topic_prefix, input.topic),
                payload,
                qos: input.qos,
                retain: input.retain,
            },
            prefix_suppressed: clear && !self.prefix.is_empty(),
        })
    }
}
