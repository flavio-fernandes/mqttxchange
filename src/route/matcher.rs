//! MQTT 3.1.1 matching behind one function, independent of router storage.
use super::filter::TopicFilter;

/// Match a concrete, nonempty topic; wildcards and NUL are invalid in topics.
/// Root wildcards do not match `$` topics. Empty levels are significant.
#[must_use]
pub fn matches(filter: &TopicFilter, topic: &str) -> bool {
    if topic.is_empty() || topic.contains(['\0', '+', '#']) {
        return false;
    }
    if topic.starts_with('$') && filter.as_str().starts_with(['+', '#']) {
        return false;
    }
    let mut topics = topic.split('/');
    for level in filter.as_str().split('/') {
        if level == "#" {
            return true;
        }
        match topics.next() {
            Some(value) if level == "+" || level == value => {}
            _ => return false,
        }
    }
    topics.next().is_none()
}
