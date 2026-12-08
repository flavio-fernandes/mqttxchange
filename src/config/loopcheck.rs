//! Bounded endpoint-cycle search using the matcher's exact filter algebra.
use super::{brokers::Broker, rules::Rule};
use crate::route::filter::{Pattern, TopicFilter};
use std::collections::BTreeMap;

/// Work limits; exhaustion permits startup with an explicit incomplete warning.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Maximum distinct endpoint nodes.
    pub nodes: usize,
    /// Maximum charged input bytes, edge visits and symbolic work units.
    pub steps: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            nodes: 128,
            steps: 100_000,
        }
    }
}

/// Search result; success is best effort, never a proof that all loops are absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// All elementary endpoint cycles were examined within the budget.
    Complete,
    /// Search was skipped or stopped at a node/work limit.
    Incomplete,
    /// The explicit allow-loops escape hatch bypassed all checks.
    Bypassed,
}

/// A proven loop (or an invalid manually constructed graph), never a heuristic accusation.
#[derive(Debug, thiserror::Error)]
pub enum LoopError {
    /// Same endpoint with no rewriting is always prohibited by configuration policy.
    #[error(
        "immediate self-loop: same endpoint requires a non-empty topic_prefix; use --allow-loops only deliberately"
    )]
    Immediate {
        /// Offending rule index.
        rule: usize,
    },
    /// A repeating cycle including a bare hash filter grows topics indefinitely.
    #[error(
        "growing # cycle: topic_prefix grows the topic on every circuit and never terminates; remove the cycle or use --allow-loops deliberately"
    )]
    Growing {
        /// One rule in the cycle.
        rule: usize,
    },
    /// At least one topic survives arbitrarily many traversals of this cycle.
    #[error(
        "topic-compatible cycle: filters still match after topic_prefix rewriting; remove the cycle or use --allow-loops deliberately"
    )]
    Cycle {
        /// One rule in the cycle.
        rule: usize,
    },
    /// Public callers must supply validated broker references and filters.
    #[error("expected validated broker references and MQTT filters before loop analysis")]
    Invalid {
        /// Offending rule index.
        rule: usize,
    },
}

impl LoopError {
    /// Rule index used by the config loader to attach original source coordinates.
    #[must_use]
    pub fn rule(&self) -> usize {
        match *self {
            Self::Immediate { rule }
            | Self::Growing { rule }
            | Self::Cycle { rule }
            | Self::Invalid { rule } => rule,
        }
    }
}

struct Edge<'a> {
    input: usize,
    output: usize,
    rule: usize,
    pattern: Pattern,
    prefix: Vec<&'a str>,
    bytes: usize,
    hash: bool,
}

struct Budget(usize);
impl Budget {
    fn spend(&mut self, amount: usize) -> Result<(), ()> {
        self.0 = self.0.checked_sub(amount).ok_or(())?;
        Ok(())
    }
}

// Constrain the ORIGINAL topic by the preimage of every hop's filter. Pairwise
// overlap alone is insufficient: all hops must agree on one common topic.
// For a growing circuit, once the accumulated prefix covers every fixed filter
// level, one more circuit proves invariance: the leading repeated prefix has
// stabilized, and only trailing # can accept indefinitely increasing lengths.
fn repeatable(edges: &[Edge<'_>], path: &[usize], budget: &mut Budget) -> Result<bool, ()> {
    let growing = path.iter().any(|i| !edges[*i].prefix.is_empty());
    let depth = path
        .iter()
        .map(|i| edges[*i].pattern.levels.len())
        .max()
        .unwrap_or(0);
    if growing && path.iter().any(|i| !edges[*i].pattern.tail) {
        return Ok(false);
    }
    let rounds = if growing { depth + 2 } else { 1 };
    let mut allowed = Pattern::any();
    let mut prefix = Vec::new();
    for _ in 0..rounds {
        for index in path {
            let edge = &edges[*index];
            budget.spend(1 + edge.bytes + prefix.len() + allowed.levels.len())?;
            let Some(preimage) = edge.pattern.preimage(&prefix) else {
                return Ok(false);
            };
            let Some(intersection) = allowed.intersection(&preimage) else {
                return Ok(false);
            };
            allowed = intersection;
            if !edge.prefix.is_empty() {
                let mut next = edge.prefix.clone();
                next.extend(prefix);
                prefix = next;
            }
        }
    }
    Ok(true)
}

// Iterative DFS avoids stack overflow even with caller-supplied large ceilings.
fn search(edges: &[Edge<'_>], nodes: usize, budget: &mut Budget) -> Result<Option<Vec<usize>>, ()> {
    let mut adjacency = vec![Vec::new(); nodes];
    for (i, edge) in edges.iter().enumerate() {
        adjacency[edge.input].push(i);
    }
    for start in 0..nodes {
        let mut visited = vec![false; nodes];
        visited[start] = true;
        let mut stack = vec![(start, 0)];
        let mut path = Vec::new();
        while let Some((node, cursor)) = stack.last_mut() {
            budget.spend(1)?;
            let Some(index) = adjacency[*node].get(*cursor).copied() else {
                visited[*node] = false;
                stack.pop();
                path.pop();
                continue;
            };
            *cursor += 1;
            let target = edges[index].output;
            if target == start {
                path.push(index);
                if repeatable(edges, &path, budget)? {
                    return Ok(Some(path));
                }
                path.pop();
            } else if target > start && !visited[target] {
                visited[target] = true;
                path.push(index);
                stack.push((target, 0));
            }
        }
    }
    Ok(None)
}

/// Check validated rules, comparing normalized endpoints rather than broker names.
/// No DNS lookup, sockets, filesystem work, or payload inspection occurs here.
///
/// # Errors
/// Returns a proven loop with its own typed diagnostic and a source rule index.
/// Resource limits return `Incomplete`, not a rejection. `allow` bypasses everything.
pub fn check(
    brokers: &[Broker],
    rules: &[Rule],
    allow: bool,
    limits: Limits,
) -> Result<Outcome, LoopError> {
    if allow {
        return Ok(Outcome::Bypassed);
    }
    let mut budget = Budget(limits.steps);
    let mut names = BTreeMap::new();
    let mut nodes = BTreeMap::new();
    for broker in brokers {
        if budget
            .spend(1 + broker.name.len() + broker.host.len())
            .is_err()
        {
            return Ok(Outcome::Incomplete);
        }
        let next = nodes.len();
        let node = *nodes.entry(broker.endpoint()).or_insert(next);
        if nodes.len() > limits.nodes {
            return Ok(Outcome::Incomplete);
        }
        names.insert(broker.name.as_str(), node);
    }
    let mut edges = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        let bytes = rule.topic.len() + rule.topic_prefix.len();
        if budget.spend(1 + bytes).is_err() {
            return Ok(Outcome::Incomplete);
        }
        let input = *names
            .get(rule.input.as_str())
            .ok_or(LoopError::Invalid { rule: index })?;
        let output = *names
            .get(rule.output.as_str())
            .ok_or(LoopError::Invalid { rule: index })?;
        if input == output && rule.topic_prefix.is_empty() {
            return Err(LoopError::Immediate { rule: index });
        }
        let filter: TopicFilter = rule
            .topic
            .parse()
            .map_err(|_| LoopError::Invalid { rule: index })?;
        let prefix = rule
            .topic_prefix
            .strip_suffix('/')
            .map(|s| s.split('/').collect())
            .unwrap_or_default();
        edges.push(Edge {
            input,
            output,
            rule: index,
            pattern: Pattern::new(&filter),
            prefix,
            bytes,
            hash: rule.topic == "#",
        });
    }
    match search(&edges, nodes.len(), &mut budget) {
        Err(()) => Ok(Outcome::Incomplete),
        Ok(None) => Ok(Outcome::Complete),
        Ok(Some(path)) => {
            let rule = edges[path[0]].rule;
            let grows = path.iter().any(|i| !edges[*i].prefix.is_empty());
            let hash = path.iter().any(|i| edges[*i].hash);
            if grows && hash {
                Err(LoopError::Growing { rule })
            } else {
                Err(LoopError::Cycle { rule })
            }
        }
    }
}
