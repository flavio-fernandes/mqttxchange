//! `simulate`: replay an input file through the real [`Router`], its token buckets
//! and keep-newest queues, on tokio's paused clock. Every session is connected and
//! every destination is an always-accepting [`FakeEgress`], so the only losses are
//! the router's own: queue shedding, the topic cap, and whatever a `--for` window
//! leaves queued. A message enters each session whose subscriptions match it, as a
//! broker would deliver it; forwarded output is not fed back as new input.
use super::{
    Format, Json, OFFLINE_INSTANCE, OfflineError, input::InputMessage, offset_text, offset_us,
    plural, qos_number, queue_text, quoted, session_json, session_text, yes_no,
};
use crate::{
    config::{
        Snapshot,
        plan::{Plan, Session},
    },
    mqtt::{
        fake::FakeEgress,
        transport::{Egress, Message},
    },
    rate::Direction,
    route::{
        matcher::matches,
        router::{DropReason, Dropped, Router, RouterError},
        transform::MQTT_TOPIC_LIMIT,
    },
};
use std::{
    collections::VecDeque,
    fmt::Write,
    task::{Context, Waker},
    time::Duration,
};
use tokio::time::Instant;

/// Immediate repolls tolerated at one virtual instant before giving up.
const MAX_REPOLLS: u32 = 1_000_000;

/// Simulation bounds.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// Stop at this virtual time; `None` runs until every queue has drained.
    pub until: Option<Duration>,
    /// Rewritten-topic byte cap; `None` is the MQTT maximum.
    pub topic_limit: Option<usize>,
}

/// Why a message, or one rule's copy of it, was not delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Evicted from a full queue so that newer messages are kept.
    QueueFull,
    /// The rewritten topic exceeds the byte cap.
    TopicTooLong,
    /// The destination refused the publish.
    PublishRejected,
    /// Still queued behind a throttle when the `--for` window ended.
    ThrottledOut,
    /// No rule on any receiving session matches the topic.
    NoMatchingRule,
    /// Scheduled after the `--for` window ended.
    AfterWindow,
}

impl Reason {
    fn key(self) -> &'static str {
        match self {
            Self::QueueFull => "queue_full",
            Self::TopicTooLong => "topic_too_long",
            Self::PublishRejected => "publish_rejected",
            Self::ThrottledOut => "throttled_out",
            Self::NoMatchingRule => "no_matching_rule",
            Self::AfterWindow => "after_window",
        }
    }
}

/// One publish accepted by a destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    /// Virtual time of acceptance.
    pub at: Duration,
    /// 1-based position of the message in the input.
    pub id: u64,
    /// Producing rule.
    pub rule: usize,
    /// Destination session.
    pub session: usize,
    /// What was published: rewritten topic and payload, original `QoS` and retain.
    pub message: Message,
}

/// One message, or one rule's copy of it, that was not delivered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discard {
    /// Virtual time of the drop.
    pub at: Duration,
    /// 1-based position of the message in the input.
    pub id: u64,
    /// Affected rule; `None` when no rule was involved.
    pub rule: Option<usize>,
    /// The rule's destination session.
    pub destination: Option<usize>,
    /// The gate (session and direction) that dropped it.
    pub gate: Option<(usize, Direction)>,
    /// Why.
    pub reason: Reason,
}

/// Everything a simulation observed, in virtual-time order.
#[derive(Debug)]
pub struct Report {
    /// Accepted publishes, in acceptance order.
    pub delivered: Vec<Delivery>,
    /// Drops, in the order they happened; end-of-run entries last.
    pub discarded: Vec<Discard>,
    /// Virtual time at which the simulation ended.
    pub end: Duration,
    topic_limit: usize,
}

/// Run `inputs` through a router built from `snapshot`.
///
/// # Errors
/// An unknown `from=` broker, a configuration without a router plan, or a
/// virtual clock that cannot be created.
pub fn run(
    snapshot: &Snapshot,
    inputs: &[InputMessage],
    options: Options,
    file: &str,
) -> Result<Report, OfflineError> {
    for input in inputs {
        if let Some(broker) = &input.from
            && !snapshot.brokers.iter().any(|b| &b.name == broker)
        {
            return Err(OfflineError::UnknownBroker {
                file: file.to_owned(),
                line: input.line,
                broker: broker.clone(),
            });
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .map_err(OfflineError::Runtime)?;
    // The router's gates read tokio's clock, so they are built inside the runtime.
    runtime.block_on(async {
        let router = Router::new(snapshot, OFFLINE_INSTANCE, options.topic_limit)?;
        Sim::new(router, inputs, options).run().await
    })
}

/// Run and render in `format`.
///
/// # Errors
/// As [`run`].
pub fn simulate(
    snapshot: &Snapshot,
    inputs: &[InputMessage],
    options: Options,
    file: &str,
    format: Format,
) -> Result<String, OfflineError> {
    let report = run(snapshot, inputs, options, file)?;
    let plan = Plan::build(snapshot, OFFLINE_INSTANCE).map_err(RouterError::from)?;
    let view = View {
        snapshot,
        sessions: &plan.sessions,
        inputs,
        report: &report,
    };
    Ok(match format {
        Format::Text => view.text(),
        Format::Json => view.json(),
    })
}

struct Sim<'a> {
    router: Router,
    egress: Vec<FakeEgress>,
    inputs: &'a [InputMessage],
    options: Options,
    start: Instant,
    report: Report,
}

impl<'a> Sim<'a> {
    fn new(mut router: Router, inputs: &'a [InputMessage], options: Options) -> Self {
        let sessions = router.plan().sessions.len();
        for session in 0..sessions {
            let _ = router.connected(session);
        }
        Self {
            router,
            egress: (0..sessions).map(|_| FakeEgress::recording()).collect(),
            inputs,
            options,
            start: Instant::now(),
            report: Report {
                delivered: Vec::new(),
                discarded: Vec::new(),
                end: Duration::ZERO,
                topic_limit: options
                    .topic_limit
                    .unwrap_or(MQTT_TOPIC_LIMIT)
                    .min(MQTT_TOPIC_LIMIT),
            },
        }
    }

    fn elapsed(&self) -> Duration {
        Instant::now().saturating_duration_since(self.start)
    }

    async fn run(mut self) -> Result<Report, OfflineError> {
        let inputs = self.inputs;
        let until = self.options.until.map(|limit| self.start + limit);
        let (mut next, mut wake) = (0, None);
        loop {
            let arrival = inputs.get(next).map(|input| self.start + input.at);
            let Some(target) = [arrival, wake].into_iter().flatten().min() else {
                break;
            };
            if until.is_some_and(|end| target > end) {
                break;
            }
            let now = Instant::now();
            if target > now {
                tokio::time::advance(target - now).await;
            }
            let elapsed = self.elapsed();
            while let Some(input) = inputs.get(next).filter(|i| i.at <= elapsed) {
                next += 1;
                self.receive(u64::try_from(next).unwrap_or(u64::MAX), input)?;
            }
            wake = self.drive()?;
        }
        self.report.end = self.options.until.unwrap_or_else(|| self.elapsed());
        self.finish(next);
        Ok(self.report)
    }

    fn receive(&mut self, id: u64, input: &InputMessage) -> Result<(), OfflineError> {
        let sessions: Vec<usize> = self
            .router
            .plan()
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| input.from.as_ref().is_none_or(|b| *b == s.broker))
            .filter(|(_, s)| s.filters.iter().any(|f| matches(f, &input.message.topic)))
            .map(|(index, _)| index)
            .collect();
        if sessions.is_empty() {
            self.discard(id, None, Reason::NoMatchingRule);
        }
        for session in sessions {
            let dropped = self.router.receive(session, id, input.message.clone())?;
            self.record(dropped);
        }
        Ok(())
    }

    /// Drive until the router reports a future wake (or none), recording results.
    fn drive(&mut self) -> Result<Option<Instant>, OfflineError> {
        for _ in 0..MAX_REPOLLS {
            let mut refs: Vec<&mut dyn Egress> = self
                .egress
                .iter_mut()
                .map(|e| e as &mut dyn Egress)
                .collect();
            let progress = self
                .router
                .drive(&mut refs, &mut Context::from_waker(Waker::noop()))?;
            self.record(progress.dropped);
            let mut recorded: Vec<VecDeque<Message>> = self
                .egress
                .iter_mut()
                .map(|e| e.take_recorded().into())
                .collect();
            let at = self.elapsed();
            for delivered in progress.delivered {
                if let Some(message) = recorded[delivered.session].pop_front() {
                    self.report.delivered.push(Delivery {
                        at,
                        id: delivered.id,
                        rule: delivered.rule,
                        session: delivered.session,
                        message,
                    });
                }
            }
            match progress.next_poll {
                Some(wait) if wait.is_zero() => {}
                Some(wait) => return Ok(Some(Instant::now() + wait)),
                None => return Ok(None),
            }
        }
        Err(OfflineError::Unsettled)
    }

    fn record(&mut self, dropped: Vec<Dropped>) {
        let at = self.elapsed();
        for drop in dropped {
            self.report.discarded.push(Discard {
                at,
                id: drop.id,
                rule: Some(drop.rule),
                destination: Some(self.router.plan().rules[drop.rule].output_session),
                gate: Some((drop.session, drop.direction)),
                reason: match drop.reason {
                    DropReason::QueueFull => Reason::QueueFull,
                    DropReason::TopicTooLong => Reason::TopicTooLong,
                    DropReason::PublishRejected => Reason::PublishRejected,
                },
            });
        }
    }

    fn discard(&mut self, id: u64, at: Option<Duration>, reason: Reason) {
        self.report.discarded.push(Discard {
            at: at.unwrap_or_else(|| self.elapsed()),
            id,
            rule: None,
            destination: None,
            gate: None,
            reason,
        });
    }

    /// Account for what the window cut off: queued entries and later input.
    fn finish(&mut self, next: usize) {
        let end = self.report.end;
        for queued in self.router.queued() {
            for rule in queued.rules {
                self.report.discarded.push(Discard {
                    at: end,
                    id: queued.id,
                    rule: Some(rule),
                    destination: Some(self.router.plan().rules[rule].output_session),
                    gate: Some((queued.session, queued.direction)),
                    reason: Reason::ThrottledOut,
                });
            }
        }
        for (index, input) in self.inputs.iter().enumerate().skip(next) {
            let id = u64::try_from(index + 1).unwrap_or(u64::MAX);
            self.discard(id, Some(input.at), Reason::AfterWindow);
        }
    }
}

struct View<'a> {
    snapshot: &'a Snapshot,
    sessions: &'a [Session],
    inputs: &'a [InputMessage],
    report: &'a Report,
}

impl View<'_> {
    fn input(&self, id: u64) -> Option<&InputMessage> {
        usize::try_from(id)
            .ok()
            .and_then(|id| self.inputs.get(id.wrapping_sub(1)))
    }

    fn topic(&self, id: u64) -> &str {
        self.input(id)
            .map_or("", |input| input.message.topic.as_str())
    }

    fn line(&self, id: u64) -> usize {
        self.input(id).map_or(0, |input| input.line)
    }

    fn destinations(&self) -> impl Iterator<Item = (usize, &Session)> {
        self.sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.publish_rules.is_empty())
    }

    fn reason_text(&self, discard: &Discard) -> String {
        let gate = discard.gate.map(|(session, direction)| {
            let session = &self.sessions[session];
            (
                session.broker.as_str(),
                direction,
                queue_text(session.queue),
            )
        });
        match (discard.reason, gate) {
            (Reason::QueueFull, Some((broker, dir, queue))) => {
                format!("queue full at {broker} {dir} (queue {queue}, newest kept)")
            }
            (Reason::ThrottledOut, Some((broker, dir, _))) => {
                format!("throttled out: still queued at {broker} {dir} when --for ended")
            }
            (Reason::TopicTooLong, _) => format!(
                "topic too long after topic_prefix (limit {} bytes)",
                self.report.topic_limit
            ),
            (Reason::PublishRejected, _) => "publish rejected by the destination".to_owned(),
            (Reason::NoMatchingRule, _) => {
                match self.input(discard.id).and_then(|i| i.from.as_deref()) {
                    Some(broker) => format!("no rule takes input from {broker} for this topic"),
                    None => "no matching rule".to_owned(),
                }
            }
            (Reason::AfterWindow, _) => "after the --for window; never sent".to_owned(),
            (Reason::QueueFull | Reason::ThrottledOut, None) => discard.reason.key().to_owned(),
        }
    }

    fn text(&self) -> String {
        let report = self.report;
        let mut out = format!(
            "simulate: {}, virtual clock +0.000s to {}\n",
            plural(self.inputs.len(), "message", "messages"),
            offset_text(report.end)
        );
        for (index, session) in self.destinations() {
            let _ = writeln!(out, "\ndestination {}", session_text(index, session));
            let delivered: Vec<_> = report
                .delivered
                .iter()
                .filter(|d| d.session == index)
                .collect();
            section(&mut out, "delivered", delivered.len());
            for d in delivered {
                let _ = writeln!(
                    out,
                    "    {}  #{}  rule[{}]  {}  {}  qos {}  retain {}",
                    offset_text(d.at),
                    d.id,
                    d.rule,
                    d.message.topic,
                    quoted(&d.message.payload),
                    qos_number(d.message.qos),
                    yes_no(d.message.retain)
                );
            }
            let dropped: Vec<_> = report
                .discarded
                .iter()
                .filter(|d| d.destination == Some(index))
                .collect();
            section(&mut out, "dropped", dropped.len());
            for d in dropped {
                let _ = writeln!(
                    out,
                    "    {}  #{}  rule[{}]  {}  {}",
                    offset_text(d.at),
                    d.id,
                    d.rule.unwrap_or_default(),
                    self.topic(d.id),
                    self.reason_text(d)
                );
            }
        }
        let unrouted: Vec<_> = report
            .discarded
            .iter()
            .filter(|d| d.destination.is_none())
            .collect();
        out.push_str(if unrouted.is_empty() {
            "\nnot routed: none\n"
        } else {
            "\nnot routed\n"
        });
        for d in unrouted {
            let _ = writeln!(
                out,
                "  {}  #{}  {}  {}",
                offset_text(d.at),
                d.id,
                self.topic(d.id),
                self.reason_text(d)
            );
        }
        let _ = writeln!(out, "\n{}", self.summary());
        out
    }

    fn count(&self, reason: Reason) -> usize {
        self.report
            .discarded
            .iter()
            .filter(|d| d.reason == reason)
            .count()
    }

    fn summary(&self) -> String {
        let mut line = format!("summary: {} delivered", self.report.delivered.len());
        for (reason, label) in [
            (Reason::QueueFull, "queue full"),
            (Reason::TopicTooLong, "topic too long"),
            (Reason::PublishRejected, "publish rejected"),
            (Reason::ThrottledOut, "throttled out"),
            (Reason::NoMatchingRule, "no matching rule"),
            (Reason::AfterWindow, "after window"),
        ] {
            let _ = write!(line, ", {} {label}", self.count(reason));
        }
        line
    }

    fn json(&self) -> String {
        let report = self.report;
        let destinations = self
            .destinations()
            .map(|(index, session)| {
                let mut fields = session_json(index, session);
                let delivered = report
                    .delivered
                    .iter()
                    .filter(|d| d.session == index)
                    .map(|d| {
                        Json::Obj(vec![
                            ("at_us", offset_us(d.at)),
                            ("id", Json::Num(d.id)),
                            ("line", Json::num(self.line(d.id))),
                            ("rule", Json::num(d.rule)),
                            ("topic", Json::str(&d.message.topic)),
                            (
                                "payload",
                                Json::str(String::from_utf8_lossy(&d.message.payload)),
                            ),
                            ("qos", Json::Num(qos_number(d.message.qos).into())),
                            ("retain", Json::Bool(d.message.retain)),
                        ])
                    })
                    .collect();
                let dropped = report
                    .discarded
                    .iter()
                    .filter(|d| d.destination == Some(index))
                    .map(|d| self.discard_json(d))
                    .collect();
                fields.push(("delivered", Json::Arr(delivered)));
                fields.push(("dropped", Json::Arr(dropped)));
                Json::Obj(fields)
            })
            .collect();
        let unrouted = report
            .discarded
            .iter()
            .filter(|d| d.destination.is_none())
            .map(|d| self.discard_json(d))
            .collect();
        let mut summary = vec![("delivered", Json::num(report.delivered.len()))];
        for reason in [
            Reason::QueueFull,
            Reason::TopicTooLong,
            Reason::PublishRejected,
            Reason::ThrottledOut,
            Reason::NoMatchingRule,
            Reason::AfterWindow,
        ] {
            summary.push((reason.key(), Json::num(self.count(reason))));
        }
        Json::Obj(vec![
            ("messages", Json::num(self.inputs.len())),
            ("end_us", offset_us(report.end)),
            ("topic_limit", Json::num(report.topic_limit)),
            ("rules", Json::num(self.snapshot.rules.len())),
            ("destinations", Json::Arr(destinations)),
            ("not_routed", Json::Arr(unrouted)),
            ("summary", Json::Obj(summary)),
        ])
        .render()
    }

    fn discard_json(&self, discard: &Discard) -> Json {
        let gate = discard.gate.map_or(Json::Null, |(session, direction)| {
            Json::Obj(vec![
                ("broker", Json::str(&self.sessions[session].broker)),
                ("session", Json::num(session)),
                ("dir", Json::str(direction.to_string())),
            ])
        });
        Json::Obj(vec![
            ("at_us", offset_us(discard.at)),
            ("id", Json::Num(discard.id)),
            ("line", Json::num(self.line(discard.id))),
            ("rule", discard.rule.map_or(Json::Null, Json::num)),
            ("topic", Json::str(self.topic(discard.id))),
            ("reason", Json::str(discard.reason.key())),
            ("gate", gate),
        ])
    }
}

fn section(out: &mut String, name: &str, count: usize) {
    if count == 0 {
        let _ = writeln!(out, "  {name}: none");
    } else {
        let _ = writeln!(out, "  {name}");
    }
}
