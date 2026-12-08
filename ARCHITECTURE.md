# Architecture

The binary is a thin CLI/exit-code boundary. `cli` discovers configuration and runs
an offline check. `config` owns snapshots and positioned diagnostics; `brokers`,
`rules` and `tls` declare strict Serde schemas; `duration` and `throttle` implement
pure grammars; `secret` provides zeroizing, non-serializable credential ownership;
`resolve` resolves scalar indirection before deserialization and preserves source
coordinates; `validate` enforces schema types and semantic constraints. There is
no network runtime yet. The library routes messages through in-memory transports. `route::filter::TopicFilter`
validates syntax, and `route::matcher::matches` is the router's matching seam: a
future indexed matcher need not change MQTT semantics. Filter intersection and
literal-prefix preimages share one exact language representation, including the
root-dollar exclusion and empty topic levels.

`config::plan::Plan` resolves sessions and router-ready rule bindings from an
immutable snapshot and an explicit instance string. Session broker indices refer
back to that same snapshot for TLS/credentials; the plan itself has no secrets.
Rebuild a plan with each snapshot, never reuse its indices with another snapshot.
Use session keys/client ids, not vector indices, for reload reconciliation.

`config::loopcheck` performs an iterative, budgeted endpoint DFS. Along each
elementary cycle it intersects every filter's preimage under preceding prefixes,
so pairwise overlap cannot falsely imply a global witness. For growing cycles,
all filters must end in `#`; repeated prefixes are checked until their leading
levels stabilize beyond every filter's fixed depth. This distinguishes infinite
growth from a topic that merely returns once. All symbolic work is charged to
the budget. Composite walks alternating different cycles may be missed, as
permitted by the best-effort contract; budget exhaustion warns rather than rejects.

## YAML choice

Use `yaml_serde` 0.10.7, maintained by The YAML Organization. Registry release
metadata supplied during review records its release on 2026-08-18, versus
`serde_norway` 0.9.42 on 2024-12-21 and `serde_yaml_ng` 0.10.0 on 2024-05-26.
The deprecated `serde_yaml` is excluded. The executable backend-contract test
feeds an unknown broker field and asserts rejection and its exact line/column;
it separately asserts positioned errors for malformed YAML. These tests, rather
than an API compatibility assumption, gate the choice.

`yaml_serde::Value` is the authoritative parsed representation and deserializes
into strict types after one scalar resolution walk. A `yaml-rust2` marked event
stream supplies original source coordinates, because `Value` alone loses them.
Positions cover block and flow syntax; an alias points to its use site (nested
alias fields fall back to that coordinate). A shape check prevents Serde string
coercion and gives safe, field-specific errors without quoting credential values.
Resolved numeric/boolean fields are interpreted by field type, while string
fields stay strings; indirection cannot inject collections or recurse. Diagnostics
never quote YAML parser errors, which could contain secrets. Credential collections
are rejected before traversal so their keys cannot leak through diagnostic paths;
the generated-secret regression was demonstrated failing before this guard.

Credentials use `Zeroizing<String>` ownership. Source YAML is also zeroized after
parsing; no promise is made that a general-purpose YAML parser erases all its
transient allocations. File permissions are checked on the opened file descriptor,
including effective-UID ownership for credentials. Unix supports these checks;
other platforms fail closed for file indirection. TLS checks here are readability
checks only, not certificate validation or broker reachability.

Configuration checks are one-shot, so lifecycle/warning events cannot repeat
within a check. The router's `Stats` registry owns the applicable rule/session counters; status
rendering and persistence will consume that registry in a later phase.

## Pacing primitives

`rate` holds the two per-direction pacing gates, without I/O; the router wires
them. Each session owns one `Limiter` and one `BoundedQueue` per direction,
labelled with a `GateLabel` (broker entry name and `in`/`out`).

`rate::limiter::Limiter` is a token bucket over `tokio::time::Instant`, so a wall
clock step cannot grant or withhold tokens. Capacity is `N`, refilled smoothly at
`N / window` in exact integer nanoseconds: `10/6s` grants 10 at once, then one per
600 ms, and idling refills to `N` and no further. `try_acquire(now)` never waits;
`acquire().await` sleeps until a token exists, is cancel safe, and counts one
`throttled_delayed` per call that waited. `Unlimited` grants everything.

`rate::queue::BoundedQueue` is a keep-newest FIFO ring. `push` never waits: on a
full queue it evicts and returns the oldest entry (so the caller can attribute the
drop to its rule) and counts `dropped_queue_full`. This is the invariant behind
"egress backpressure never propagates to ingress". An `unlimited` queue is bounded
by `UNBOUNDED_QUEUE_CEILING` (1,000,000 entries) and warns once per rising depth
threshold (10k, 100k, 250k, 500k; re-armed below half the threshold).

The drain order matters for keep-newest: await the token first, then pop the head.
Popping first and then waiting would hold one message outside the queue where
eviction cannot reach it, making the effective capacity `queue + 1`.

## Router and transport boundary

`Router::new` builds a plan from the same snapshot as its transforms. `receive`
never waits: it matches only that session's input rules and appends to its ingress
queue, counting matches before shedding so loss is attributable to every affected
rule. `drive` drains each ingress gate through its token bucket, transforms each
matching delivery, and appends to each destination's independent egress queue.
Each egress drains through its own bucket. **Egress backpressure never propagates
to ingress.** A full destination queue drops oldest; an unavailable transport
leaves the head in that queue, where it remains eligible for eviction.

The core has no tasks or sockets. The owner calls `poll_ingress` for each source
and `drive` on transport readiness and its returned `next_poll` timer. Each gate
gets a 64-message quantum; a zero timer means yield and poll again. A drive call
services ingress gates before egress gates, so a burst submitted before driving
may shed even with a ready destination. This explicit ordering is also the
simulator contract. Drop records are returned to the caller, never accumulated
in router state. Message observation IDs are caller labels, not packet IDs.

`Ingress::poll_receive` and `Egress::poll_publish` are the narrow message seams.
Pending publish admission **must not send or retain a message**; it registers a
waker and allows a different head on the next call. Ready success is ordered
acceptance, not a broker acknowledgement. Accepted QoS packets and packet IDs
belong to the transport and its bounded in-flight window. The token is consumed
only on successful acceptance; there is no hidden pending publish outside the
queue. A rejected publish is counted and discarded; a disconnect retains the
queued head, disables draining and calls `Egress::reset` to cancel old work and
release all packet IDs/in-flight slots. Receive-side disconnects must call
`Router::disconnected` too. Only call `connected` after reconnect and subscription
restoration; the router does not implement network backoff or resubscription.

`mqtt::fake` provides a finite ingress stream and an ordered egress recorder,
permanent blocking, N injected disconnects and a held-ACK QoS window. The 50-cycle
test populates live in-flight state before each failure and proves reset empties
it, queued work survives, counter vectors stay fixed, and publishing still works.
This proves the seam's lifecycle, not any future MQTT client's implementation.

`route::transform::Transform` is reusable by offline tools. Its optional API cap
is clamped to the MQTT 65,535-byte maximum. Retained empty payloads suppress a
nonempty payload prefix; topic prefixes, QoS and retain are otherwise preserved.

`router::Stats` is the single counter owner. Times are optional Unix milliseconds;
counts saturate. Queue depth is a live gauge and can decrease. Counters are not yet
persisted or reconciled across reload. `suspected_loop` is reserved at zero until
the runtime loop detector is implemented. Payloads are deliberately omitted from
Debug and all router logs; trace payload rendering is left to observability work.

## Offline dry runs

`offline::explain` and `offline::simulate` reuse the router; they do not reimplement it.
`explain` builds a `Router` and walks its plan in declaration order, applying
`route::matcher::matches` and `Router::transform`, which returns the same transforms
that `drive` applies. `simulate` drives a real `Router` over `FakeEgress` recorders on
a current-thread tokio runtime with a paused clock (`start_paused`,
`tokio::time::advance`). The gates read `tokio::time::Instant`, so they see virtual time
without any change to their code. This is why the library enables tokio's `test-util`
feature. The clock is paused only inside the simulator's own runtime, never in a
service runtime. Two read-only seams were added for it, and both hold no router state:

* `Progress::delivered`: id, rule and session for each accepted publish in a drive call
* `Router::queued`: the entries still waiting at each gate

The simulator advances to the earlier of the next input time and the router's
`next_poll`, then receives before it drives. That is the order the drop-selection
tests use, and `tests/offline.rs` replays that table through the simulator at both
the ingress and the egress gate.
