# MQTT sessions

Normal invocation now runs the network bridge; `--check`, `--print-plan`, `explain`
and `simulate` remain offline. There is one `rumqttc` client/event loop per planned
session, with its stable client ID. All brokers may be unavailable at startup.

## Wire fidelity and readiness

Sessions use MQTT **5**, clean start and zero session expiry. MQTT 5 is needed for
retain-as-published subscriptions: MQTT 3.1.1 clears RETAIN on live deliveries,
so it cannot meet transparent retain forwarding. There is no silent downgrade to
3.1.1. Brokers must support MQTT 5 (including retain-as-published).

The whole filter union is subscribed at QoS 2 with retain-as-published enabled.
Publish admission stays closed until SUBACK grants QoS 2 for **every** filter.
A denial or lower grant is a recoverable session failure, not permission to drain
with reduced fidelity. Output-only sessions become ready after CONNACK.

Both `Ingress` and `Egress` use the unchanged router contracts. The owner must
poll ingress even for output-only sessions, to service ACKs and reconnect timers.
The poll future owns the event loop across Pending; it is not cancelled and
restarted at each poll. Runtime wakes and token deadlines drive the router.

## Reconnect and bounded state

Every failure drops the entire old event loop, socket, client request channel,
packet IDs and replay state. `EventLoop::clean()` alone is deliberately not used:
it retains replay requests. A new clean session must subscribe before any publish.
Admissions are bounded to 16, including messages still in the request channel;
Pending never accepts or stores the candidate. QoS 1/2 admissions retire on
PUBACK/PUBCOMP, and QoS 0 on the outgoing publish event. The external router queues
remain intact across reconnect; already-admitted but unacknowledged work is
abandoned. This is a freshness-oriented bridge, not durable store-and-forward.

Backoff is independent per session: full uniform jitter in `[0, ceiling]`, ceilings
500, 1000, 2000, 4000, 8000, 16000, 32000, 60000 ms (then capped).
Only a connection lasting at least 30 seconds resets the ceiling. The connection
clock starts at CONNACK. Socket connection attempts have a ten-second timeout.

Logs identify broker, stable session ID, endpoint, TLS and `auth=user:<redacted>`
(or `none`). Raw library errors, MQTT options and credentials are never formatted.
Failures log immediately when classification changes, otherwise at most once per
minute, with the suppressed count. Recovery also reports suppressed failures.
Router counters report connected transitions only after subscription readiness;
received/published counters retain their admission-based meanings.
`bookkeeping()` exposes actual sampled rumqttc inflight/pending gauges and the
transport admission count plus discarded-generation count for lifecycle tests.

TLS uses rustls (see ARCHITECTURE.md for why): system trust by default, with
optional PEM CA and PKCS#8 PEM client identity. Local malformed material is a
startup configuration error naming the `tls.` field; remote TLS and
authentication failures retry. The failure log carries `state=` (`auth-failure`,
`refused`, `tls-failure`, `timeout`, `unreachable`) and, for TLS, `reason=`.
`insecure_skip_verify: true` logs a WARN on every connection (each CONNACK),
not rate-limited, because every such connection is unauthenticated.

`tests/tls_live.rs` proves TLS against a real `eclipse-mosquitto:2` with a CA,
server and client certificates generated at test time (never committed): server
TLS with `ca_file` and a message across the bridge, mutual TLS (and rejection
without the certificate), a wrong CA failing within milliseconds as
`tls-failure reason=certificate-unknown-issuer`, and `insecure_skip_verify`
warning on each of three connects. These tests are opt-in: unless
`MQTTX_REQUIRE_LIVE=1` is set, they print `SKIP` with the reason and do not even
probe podman/docker. `scripts/live-smoke.sh` sets that variable; an unusable
engine is then a failure, never a silent skip.

## Verification

`scripts/ci-local.sh all` includes paused-clock backoff tests, actual rumqttc over
loopback sockets with a broker fixture withholding acknowledgements, and a live
smoke test. Live tests skip by default even if an engine is installed (as on CI);
use `cargo test --locked --all-features -- --nocapture` to see the skip reasons.
The ordinary hermetic suite still runs. After building, run
`python3 scripts/test-live-gate.py` (optionally passing a target directory) to
prove compiled tests skip without probing an available fake engine unless opted
in, and fail rather than skip when an opted-in engine cannot start containers.
On the container host, after building,
run `bash scripts/live-smoke.sh` to require the live result. It launches two
`docker.io/library/eclipse-mosquitto:2` containers and forwards six messages through
the real router, covering QoS 0/1/2 with RETAIN true and false. Test containers are
stopped on exit. The reconnect fixture verifies subscription wire ordering and
fills all 16 QoS1/2 slots before each reset; a final publication must be ACKed.

Signal handling, bounded shutdown drain, reload reconciliation and durable status
remain lifecycle work; cancelling the runtime currently closes all sessions.
