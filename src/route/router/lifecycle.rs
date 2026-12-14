//! Queue/counter migration is separate from the hot routing path.
use super::{
    Context, Direction, DropReason, Egress, GateLabel, Limiter, Progress, Router, RouterError,
    RuleStats, SessionStats, timestamp,
};
use std::collections::BTreeMap;

impl Router {
    /// Move retained gates into a prepared router. Indices are reconciled by
    /// identity, never by declaration order. Removed rule accounting is retained
    /// after active rows so already transformed egress entries can still drain.
    pub(crate) fn inherit(&mut self, old: &mut Self) {
        self.boot_at = old.boot_at;
        self.stats.history = old.stats.history.take();
        for label in &mut self.rule_labels {
            if !old.rule_keys.contains(&label.identity) {
                label.state = "added".into();
            }
        }
        let active = self.plan.rules.len();
        let mut mapping = Vec::new();
        for (index, key) in old.rule_keys.iter().enumerate() {
            let target = self
                .rule_keys
                .iter()
                .position(|k| k == key)
                .unwrap_or_else(|| {
                    self.rule_keys.push(key.clone());
                    let mut label = old.rule_labels[index].clone();
                    label.state = "removed".into();
                    self.rule_labels.push(label);
                    self.stats.rules.push(RuleStats::default());
                    self.rule_keys.len() - 1
                });
            self.stats.rules[target] = old.stats.rules[index].clone();
            mapping.push(target);
        }
        let mut gates: BTreeMap<_, _> = std::mem::take(&mut old.gates)
            .into_iter()
            .enumerate()
            .map(|(i, g)| (old.plan.sessions[i].key.clone(), (i, g)))
            .collect();
        self.stats.retired_sessions = std::mem::take(&mut old.stats.retired_sessions);
        for index in 0..self.plan.sessions.len() {
            let session = &self.plan.sessions[index];
            if let Some(mut retired) = self.stats.retired_sessions.remove(&session.key) {
                retired.connected_since = None;
                retired.ready = false;
                retired.current_queue_depth = 0;
                retired.ingress_queue_depth = 0;
                retired.egress_queue_depth = 0;
                self.stats.sessions[index] = retired;
            }
            let Some((old_index, mut gates)) = gates.remove(&session.key) else {
                continue;
            };
            self.stats.sessions[index] = old.stats.sessions[old_index].clone();
            for (direction, gate) in [
                (Direction::In, &mut gates.input),
                (Direction::Out, &mut gates.output),
            ] {
                for event in gate.queue.iter_mut() {
                    event.rules = event
                        .rules
                        .iter()
                        .map(|r| mapping[*r])
                        .filter(|r| direction == Direction::Out || *r < active)
                        .collect();
                }
                if old.plan.sessions[old_index].throttle != session.throttle {
                    gate.limiter =
                        Limiter::new(GateLabel::new(&session.broker, direction), session.throttle);
                }
            }
            self.gates[index] = gates;
            let policy = self.plan.sessions[index].queue;
            for direction in [Direction::In, Direction::Out] {
                let gate = match direction {
                    Direction::In => &mut self.gates[index].input,
                    Direction::Out => &mut self.gates[index].output,
                };
                let evicted = gate.queue.resize(policy);
                if !evicted.is_empty() {
                    tracing::warn!(session = %self.plan.sessions[index].key, dir = %direction, dropped = evicted.len(), "reload queue shrank; oldest messages dropped");
                }
                for event in evicted {
                    self.record_drop(
                        index,
                        direction,
                        event,
                        DropReason::QueueFull,
                        &mut Vec::new(),
                    );
                }
            }
            self.depths(index);
        }
        for (key, (index, _)) in gates {
            self.stats
                .retired_sessions
                .insert(key, old.stats.sessions[index].clone());
        }
        tracing::info!(
            active_rules = active,
            retired_rules = self.rule_keys.len() - active,
            "rule counters reconciled by identity"
        );
    }

    /// Clear live counters, preserving connection and queue gauges. Persistence
    /// consumers own their history; this never rewrites their snapshots.
    pub fn reset_stats(&mut self) {
        self.stats.history = Some(Box::new(self.status_report()));
        self.stats.rules.fill(RuleStats::default());
        self.stats.retired_sessions.clear();
        for index in 0..self.gates.len() {
            let connected_since = self.stats.sessions[index].connected_since;
            let ready = self.stats.sessions[index].ready;
            self.stats.sessions[index] = SessionStats {
                connected_since,
                ready,
                ..SessionStats::default()
            };
            self.depths(index);
        }
        tracing::info!("live counters reset");
    }

    /// Log every field from the same registry used by the router, including
    /// removed identities. No credentials or message payloads are included.
    pub fn dump_stats(&self) {
        if let Ok(table) = self
            .status_report()
            .render(crate::status::By::Rule, false, false, false)
        {
            tracing::info!(?table, "status summary");
        }
        for (index, stats) in self.stats.rules.iter().enumerate() {
            tracing::info!(rule = index, identity = %self.rule_keys[index], retired = index >= self.plan.rules.len(), counters = ?stats, "rule counters");
        }
        for (session, stats) in self.plan.sessions.iter().zip(&self.stats.sessions) {
            tracing::info!(broker = %session.broker, session = %session.key, counters = ?stats, "session counters");
        }
        for (session, stats) in &self.stats.retired_sessions {
            tracing::info!(%session, counters = ?stats, "retired session counters");
        }
    }

    /// Drain selected egress gates only, using their existing token buckets.
    /// No ingress is routed or accepted during this operation.
    /// # Errors
    /// Transport count does not match the plan.
    pub fn drain(
        &mut self,
        selected: &[usize],
        transports: &mut [&mut dyn Egress],
        cx: &mut Context<'_>,
    ) -> Result<Progress, RouterError> {
        if transports.len() != self.gates.len() {
            return Err(RouterError::Transports {
                expected: self.gates.len(),
                actual: transports.len(),
            });
        }
        let mut progress = Progress::default();
        for &index in selected {
            if index >= self.gates.len() {
                return Err(RouterError::Session(index));
            }
            self.publish_output(index, transports[index], cx, &mut progress);
            self.depths(index);
        }
        Ok(progress)
    }

    /// Count and discard remaining queues at a lifecycle deadline. Returns the
    /// number of messages, not fan-out rule attributions.
    pub(crate) fn discard(&mut self, selected: &[usize]) -> u64 {
        let mut total = 0u64;
        for &index in selected {
            let mut count = 0u64;
            let gates = &mut self.gates[index];
            for gate in [&mut gates.input, &mut gates.output] {
                while let Some(event) = gate.queue.pop() {
                    count = count.saturating_add(1);
                    for rule in event.rules {
                        let stats = &mut self.stats.rules[rule];
                        stats.dropped_drain_timeout = stats.dropped_drain_timeout.saturating_add(1);
                        stats.last_drop_at = Some(timestamp());
                    }
                }
            }
            let stats = &mut self.stats.sessions[index];
            stats.dropped_drain_timeout = stats.dropped_drain_timeout.saturating_add(count);
            if count > 0 {
                tracing::warn!(session = %self.plan.sessions[index].key, dropped = count, "lifecycle drain ended; remaining queued messages dropped");
            }
            total = total.saturating_add(count);
            self.depths(index);
        }
        total
    }
}
