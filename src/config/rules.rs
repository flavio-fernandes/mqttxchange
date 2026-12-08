//! Routing declarations, without routing or topic matching.
use serde::Deserialize;

/// A directed forwarding rule. Identity excludes the payload prefix.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Source broker name.
    #[serde(rename = "in")]
    pub input: String,
    /// Destination broker name.
    #[serde(rename = "out")]
    pub output: String,
    /// Standard MQTT subscription filter.
    pub topic: String,
    /// Bytes prepended to a forwarded payload.
    #[serde(default)]
    pub prefix: String,
    /// Topic level prefix, empty or ending in `/`.
    #[serde(default)]
    pub topic_prefix: String,
}
