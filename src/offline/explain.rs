//! `explain`: what every rule does with one hypothetical message, decided by the
//! router's own plan, matcher and per-rule [`Transform`](crate::route::transform::Transform).
use super::{
    Format, Json, OFFLINE_INSTANCE, OfflineError, plural, qos_number, quoted, session_json,
    session_text, yes_no,
};
use crate::{
    config::{Snapshot, rules::Rule},
    mqtt::transport::Message,
    route::{matcher::matches, router::Router, transform::TopicTooLong},
};
use std::{collections::BTreeSet, fmt::Write};

enum Outcome {
    NoMatch(&'static str),
    Forward { message: Message, suppressed: bool },
    TooLong(TopicTooLong),
}

struct Row {
    rule: usize,
    input: usize,
    output: usize,
    filter: String,
    outcome: Outcome,
}

struct View<'a> {
    snapshot: &'a Snapshot,
    router: &'a Router,
    message: &'a Message,
    rows: Vec<Row>,
}

/// Explain `message`, as if each rule's source broker delivered it, in `format`.
///
/// `topic_limit` is the rewritten-topic byte cap (`None`: the MQTT maximum).
///
/// # Errors
/// A topic that cannot be published, or a configuration without a router plan.
pub fn explain(
    snapshot: &Snapshot,
    message: &Message,
    topic_limit: Option<usize>,
    format: Format,
) -> Result<String, OfflineError> {
    if !super::concrete_topic(&message.topic) {
        return Err(OfflineError::Topic);
    }
    let router = Router::new(snapshot, OFFLINE_INSTANCE, topic_limit)?;
    let rows = router
        .plan()
        .rules
        .iter()
        .map(|planned| {
            let outcome = if matches(&planned.filter, &message.topic) {
                match router
                    .transform(planned.rule_index)
                    .map(|t| t.apply(message))
                {
                    Some(Ok(out)) => Outcome::Forward {
                        message: out.message,
                        suppressed: out.prefix_suppressed,
                    },
                    Some(Err(error)) => Outcome::TooLong(error),
                    None => Outcome::NoMatch("internal: rule has no transform"),
                }
            } else {
                Outcome::NoMatch(mismatch(planned.filter.as_str(), &message.topic))
            };
            Row {
                rule: planned.rule_index,
                input: planned.input_session,
                output: planned.output_session,
                filter: planned.filter.as_str().to_owned(),
                outcome,
            }
        })
        .collect();
    let view = View {
        snapshot,
        router: &router,
        message,
        rows,
    };
    Ok(match format {
        Format::Text => view.text(),
        Format::Json => view.json(),
    })
}

fn mismatch(filter: &str, topic: &str) -> &'static str {
    if topic.starts_with('$') && filter.starts_with(['+', '#']) {
        "topics starting with $ never match a leading wildcard"
    } else {
        "topic does not match"
    }
}

fn retained_delete(message: &Message) -> bool {
    message.retain && message.payload.is_empty()
}

impl View<'_> {
    fn rule(&self, row: &Row) -> &Rule {
        &self.snapshot.rules[row.rule]
    }

    fn session(&self, index: usize) -> String {
        session_text(index, &self.router.plan().sessions[index])
    }

    fn text(&self) -> String {
        let message = self.message;
        let mut out = format!(
            "explain: topic {}, payload {} bytes, qos {}, retain {}{}\n",
            message.topic,
            message.payload.len(),
            qos_number(message.qos),
            yes_no(message.retain),
            if retained_delete(message) {
                " (a retained delete)"
            } else {
                ""
            }
        );
        for row in &self.rows {
            self.row_text(row, &mut out);
        }
        let _ = writeln!(out, "\n{}", self.summary());
        out
    }

    fn row_text(&self, row: &Row, out: &mut String) {
        let rule = self.rule(row);
        let head = if matches!(row.outcome, Outcome::NoMatch(_)) {
            "NO MATCH"
        } else {
            "MATCH"
        };
        let _ = write!(
            out,
            "{head:<9}rule[{}]  {} -> {}  topic {}",
            row.rule, rule.input, rule.output, row.filter
        );
        let suppressed = match &row.outcome {
            Outcome::NoMatch(reason) => {
                let _ = writeln!(out, "  ({reason})");
                return;
            }
            Outcome::TooLong(error) => {
                let _ = writeln!(
                    out,
                    "\n  session      {}  ->  {}\n  out topic    DROPPED: {} bytes after topic_prefix, limit {} (topic too long; shorten topic_prefix or remove the routing cycle)",
                    self.session(row.input),
                    self.session(row.output),
                    error.bytes,
                    error.limit
                );
                return;
            }
            Outcome::Forward { suppressed, .. } => *suppressed,
        };
        let _ = writeln!(
            out,
            "\n  session      {}  ->  {}",
            self.session(row.input),
            self.session(row.output)
        );
        let _ = write!(
            out,
            "  out topic    {}{}",
            rule.topic_prefix, self.message.topic
        );
        if !rule.topic_prefix.is_empty() {
            let _ = write!(
                out,
                "  (topic_prefix {})",
                quoted(rule.topic_prefix.as_bytes())
            );
        }
        let size = self.message.payload.len();
        let prefix = rule.prefix.len();
        let payload = if retained_delete(self.message) {
            "<empty>  (0 bytes, retained delete)".to_owned()
        } else if prefix == 0 {
            format!("<payload>  ({size} bytes, unchanged)")
        } else {
            format!(
                "{}<payload>  (prefix {prefix}B + payload {size}B = {} bytes)",
                rule.prefix.escape_debug(),
                prefix + size
            )
        };
        let _ = writeln!(
            out,
            "\n  out payload  {payload}\n  qos/retain   qos {}, retain {} (preserved from the inbound message)\n  prefix       {}",
            qos_number(self.message.qos),
            yes_no(self.message.retain),
            prefix_text(rule, self.message, suppressed)
        );
    }

    /// Matches, distinct destinations, topic-too-long drops, suppressed prefixes.
    fn tally(&self) -> (usize, usize, usize, usize) {
        let (mut matched, mut too_long, mut suppressed) = (0, 0, 0);
        let mut destinations = BTreeSet::new();
        for row in &self.rows {
            match &row.outcome {
                Outcome::NoMatch(_) => continue,
                Outcome::TooLong(_) => too_long += 1,
                Outcome::Forward { suppressed: s, .. } => {
                    destinations.insert(row.output);
                    suppressed += usize::from(*s);
                }
            }
            matched += 1;
        }
        (matched, destinations.len(), too_long, suppressed)
    }

    fn summary(&self) -> String {
        let (matched, destinations, too_long, suppressed) = self.tally();
        let mut line = format!(
            "{}, {}, {}",
            plural(self.rows.len(), "rule", "rules"),
            plural(matched, "match", "matches"),
            plural(destinations, "destination", "destinations")
        );
        if too_long > 0 {
            let _ = write!(line, ", {too_long} dropped (topic too long)");
        }
        if suppressed > 0 {
            let _ = write!(
                line,
                ", prefix suppressed on {suppressed} (retained delete)"
            );
        }
        line
    }

    fn json(&self) -> String {
        let message = self.message;
        let rows = self.rows.iter().map(|row| self.row_json(row)).collect();
        let (matched, destinations, too_long, suppressed) = self.tally();
        Json::Obj(vec![
            (
                "message",
                Json::Obj(vec![
                    ("topic", Json::str(&message.topic)),
                    ("payload_bytes", Json::num(message.payload.len())),
                    ("qos", Json::Num(qos_number(message.qos).into())),
                    ("retain", Json::Bool(message.retain)),
                    ("retained_delete", Json::Bool(retained_delete(message))),
                ]),
            ),
            ("rules", Json::Arr(rows)),
            (
                "summary",
                Json::Obj(vec![
                    ("rules", Json::num(self.rows.len())),
                    ("matches", Json::num(matched)),
                    ("destinations", Json::num(destinations)),
                    ("dropped_topic_too_long", Json::num(too_long)),
                    ("prefix_suppressed", Json::num(suppressed)),
                ]),
            ),
        ])
        .render()
    }

    fn row_json(&self, row: &Row) -> Json {
        let rule = self.rule(row);
        let sessions = &self.router.plan().sessions;
        let mut fields = vec![
            ("rule", Json::num(row.rule)),
            ("in", Json::str(&rule.input)),
            ("out", Json::str(&rule.output)),
            ("filter", Json::str(&row.filter)),
            (
                "matched",
                Json::Bool(!matches!(row.outcome, Outcome::NoMatch(_))),
            ),
        ];
        match &row.outcome {
            Outcome::NoMatch(reason) => fields.push(("reason", Json::str(*reason))),
            Outcome::TooLong(error) => {
                fields.push((
                    "source",
                    Json::Obj(session_json(row.input, &sessions[row.input])),
                ));
                fields.push((
                    "destination",
                    Json::Obj(session_json(row.output, &sessions[row.output])),
                ));
                fields.push((
                    "dropped",
                    Json::Obj(vec![
                        ("reason", Json::str("topic_too_long")),
                        ("bytes", Json::num(error.bytes)),
                        ("limit", Json::num(error.limit)),
                    ]),
                ));
            }
            Outcome::Forward {
                message,
                suppressed,
            } => {
                fields.push((
                    "source",
                    Json::Obj(session_json(row.input, &sessions[row.input])),
                ));
                fields.push((
                    "destination",
                    Json::Obj(session_json(row.output, &sessions[row.output])),
                ));
                fields.extend([
                    ("out_topic", Json::str(&message.topic)),
                    ("topic_prefix", Json::str(&rule.topic_prefix)),
                    (
                        "out_payload",
                        Json::str(String::from_utf8_lossy(&message.payload)),
                    ),
                    ("out_payload_bytes", Json::num(message.payload.len())),
                    ("prefix", Json::str(&rule.prefix)),
                    (
                        "prefix_applied",
                        Json::Bool(!rule.prefix.is_empty() && !retained_delete(self.message)),
                    ),
                    ("prefix_suppressed", Json::Bool(*suppressed)),
                    ("qos", Json::Num(qos_number(message.qos).into())),
                    ("retain", Json::Bool(message.retain)),
                    ("dropped", Json::Null),
                ]);
            }
        }
        Json::Obj(fields)
    }
}

fn prefix_text(rule: &Rule, message: &Message, suppressed: bool) -> String {
    let prefix = quoted(rule.prefix.as_bytes());
    match (retained_delete(message), suppressed, rule.prefix.is_empty()) {
        (true, true, _) => format!(
            "SUPPRESSED: retained delete (retain set, empty payload); {prefix} not prepended, payload stays empty"
        ),
        (true, false, _) => "none configured; retained delete forwarded empty".to_owned(),
        (false, _, true) => "none configured".to_owned(),
        (false, _, false) => format!("applied {prefix} ({} bytes)", rule.prefix.len()),
    }
}
