# Container end-to-end harness

## Quick start

```sh
tests/e2e/run.sh                    # build the image, then run every scenario
cargo build --locked --features http-metrics
MQTTX_BIN="$PWD/target/debug/mqttxchange" tests/e2e/run.sh
MQTTX_BIN="$PWD/target/debug/mqttxchange" tests/e2e/run.sh T3
MQTTX_BIN="$PWD/target/debug/mqttxchange" tests/e2e/run.sh --keep T2
```

Needs Linux, Bash, Python 3, and rootless Podman or Docker. Everything else — the reference
material an existing contributor needs — is below.

---

Linux, Bash, Python 3 (standard library only), and rootless Podman or ordinary
rootful Docker (invoking user in the docker group) are required. No host MQTT
clients, compose, credentials, or LAN services are used.
Brokers bind only loopback on dynamically allocated ports. A port-allocation race
fails visibly; the harness never retries a scenario. Host networking is deliberate:
HTTP chooses its port only after every broker demonstrably listens, so this
stack cannot reuse its own not-yet-bound HTTP port for a later broker.
`MQTTX_BIN` runs on the host and reaches exactly the same brokers as image mode.

```sh
# Default: build the http-metrics image, then discover and run every scenario.
tests/e2e/run.sh

# Reuse a compatible host binary. The feature is mandatory, not a skip condition.
cargo build --locked --features http-metrics
MQTTX_BIN="$PWD/target/debug/mqttxchange" tests/e2e/run.sh
MQTTX_BIN="$PWD/target/debug/mqttxchange" tests/e2e/run.sh T3

# Multiple selected scenarios, debugging, or a different engine:
CONTAINER_ENGINE=docker tests/e2e/run.sh T1 T4
MQTTX_BIN="$PWD/target/debug/mqttxchange" tests/e2e/run.sh --keep T2
```

Missing Podman falls back to Docker; missing both is an explicit error. `MQTTX_BIN`
must execute on this host (including its libc). Without it, the Containerfile builds
with `--locked --release --features http-metrics`. `MQTTX_IMAGE` changes the image
tag; `MQTTX_MOSQUITTO_IMAGE` changes the broker/client image (default
`docker.io/library/eclipse-mosquitto@sha256:fa12172a051310efe5bcb7a6a11b77bd5faacb82cbacd7742aa758bf024fd8e4`,
the Mosquitto 2.1.4 multi-platform index). Broker and client use the same pinned
bytes per platform. Digest updates are deliberate commits; custom overrides
should also use a reviewed digest. Run the complete harness, including T8b, under
`umask 077` when checking hosted-runner parity. The hosted `e2e` job is part of
the eight-job PR gate and is pinned to `ubuntu-24.04`: Ubuntu 26.04's container
stack makes Mosquitto's config `open()` return `EACCES` (see the pin's comment in
[ci.yml](../../.github/workflows/ci.yml)). A local pass is not hosted evidence.

Fixture permissions do not depend on the caller's umask: broker `.conf` and
`rules.yaml` files are explicitly 0644 (settings and paths, no credentials).
`brokers.yaml` can contain credentials and is explicitly 0600, including rewrites;
the host app and test app image both read it as its host owner. Under Docker,
fixture writers (password hashes and TLS material), the test service, and its
probe/status clients run with explicit `--user <host-uid>:<host-gid>`. Under rootless
Podman, the service and private readers additionally use `--userns=keep-id`:
numeric `--user` alone would select a subordinate host UID. Podman fixture writers
instead use `--userns=host --user 0:0`, the explicit default rootless mapping where
container root maps to the invoking host user, not host root. This avoids expensive
cold keep-id image-storage remapping on hosts without idmapped overlay support;
the TLS helper's 90-second launch budget is unchanged.
The broker keeps its image identity; its entrypoint and privilege drop are unchanged.
This is the separate `tests/e2e/Containerfile` image, not the production image:
the production UID 10001, read-only-rootfs contract and Compose settings are unchanged.
The test service also runs with a read-only rootfs, no capabilities and
no-new-privileges; only its fixture bind mount is writable. No permission is widened
to let the host access its 0660 status socket or 0750 runtime directory.
The run's artifact root is 0700. Existing Mosquitto password-hash and disposable
TLS leaf-file modes remain unchanged at 0644 for the broker UID; CA private keys
and `file:` credential files retain 0600. Never upload these generated fixtures.
`python3 tests/e2e/check-fixtures.py` checks strict/permissive umasks and credential
protection; `--live` additionally checks the config bind mount as container UID
1883. That probe deliberately starts unprivileged: the image's default entrypoint
starts as root on some hosts and can read a 0600 config before dropping privileges.
Thus a passing default-root local run alone does not prove config portability.

`python3 tests/e2e/check_identity.py` checks all five identity-sensitive launch
sites (password, TLS, service, probe, status), both engine argument contracts,
unchanged broker identity, private config modes, and service hardening with test
doubles. It runs in the canonical fixture CI gate. `--source /path/to/old/tests/e2e`
accepts an old implementation for red proof. Real ownership and host socket access
are verified by running the complete suite in image mode under each engine;
do not substitute `MQTTX_BIN` for this engine-compatibility proof.

`budgets.py` is the executable timing specification: the ordinary suite has a
cumulative 12-minute (720-second) watchdog; T8b has a separate 4-minute
(240-second) soak budget (including setup/cleanup). The two budgets
cannot borrow from each other; the final table reports both costs. Cleanup is
uninterruptible but charged, and an overrun fails even on the last scenario.
Cold Rust builds and image downloads are
prerequisites and separately bounded, not counted as scenario execution. The final
table reports scenario execution including stack startup/collection/cleanup.
Exceeding the watchdog is a failure, never a skipped PASS. Exit codes are 0 for
success, 1 for scenario/setup/cleanup failure, 2 for shell prerequisites or CLI
usage errors, 124 for the suite deadline, and 130 for SIGINT/SIGTERM interruption.
Deadline expiration still collects logs, tears down the stack and prints the table.
It labels the interrupted row `DEADLINE`, not an assertion `FAIL`, and names the
phase, elapsed/allowed seconds, active scenario and interrupted Python operation.
An overrun during cleanup is identified as `stack.finish/cleanup`. Diagnostics
also go to that scenario's `failure.txt` for the CI failure upload.

The `e2e-budget` CI job derives the active `e2e` timeout from the same module:
twice the combined phase budgets plus eight minutes for toolchain installation,
cold compilation, image pulls and log upload (40 minutes currently). This provides
hosted-runner job headroom without loosening either scenario-phase watchdog.
Change the timing specification there, not a second workflow literal. The
deadline/accounting regressions run in local CI; `tests/e2e/check-deadline.py`
asserts the shared timeout and the eight-job gate.

## Evidence and ownership

The printed artifacts directory is retained on success **and** failure. Set
`E2E_ARTIFACTS` to an absolute, fresh, short directory to choose it; Unix socket path
length limits apply. Each scenario has broker configs, subscriber debug/transcript
logs, every broker's logs, app logs, and any failure traceback. T3/T4 save live CLI
status and metrics; T5 saves all `(monotonic_time, health_code, ready_code, alive)`
samples in `health.json`. Startup failures also collect whatever was created.

Before cleanup, each broker that never passed its QoS1 readiness barrier gets a
`B<n>-startup.log` JSON artifact: engine name and `--version` output, exact `run`
argv (a JSON array preserves argument boundaries), the engine's own mount-only
`inspect --format '{{json .Mounts}}'`, and `ls -ldn` for every bind source and its
parent. Numeric owners avoid disclosing account names. Each diagnostic subprocess
has a five-second deadline; failures retain their return code/stderr or exception
type without suppressing the original startup failure or skipping cleanup. This
also covers failed `run` calls, partial setup, child stacks and `--keep` runs.
Only mount metadata is inspected, never container environment or fixture contents.
Keep the artifact root private; upload only `**/*.log` and `**/failure.txt`, never
configs, password files, keys or certificates. Paths in diagnostics identify the
test checkout; inspect artifacts before sharing outside the project.

`python3 tests/e2e/check-broker-diagnostics.py` checks the collector with test
doubles (including failed probes and cleanup). `--live --artifacts /path/to/fresh-dir`
forces a real broker config-open failure by mounting an empty config directory,
then checks the resulting startup artifact, broker error and owned-resource cleanup.
`--lib /path/to/old/lib.py` runs the same regression against an older implementation
for red proof. The forced failure is a diagnostic test, not a passing E2E scenario.

Normal exit, assertion failure, SIGINT, SIGTERM and watchdog expiration all tear
down owned processes and containers. Cleanup has its own deadlines and errors fail
the run. `--keep` deliberately retains brokers, client container and app (including
on failure); subscribers are closed. Its `keep.json` records engine, exact owned
container names, host app PID (if applicable), and HTTP port. Inspect these, then
terminate that app and remove **only those names** with the recorded engine. No
host checkout, build cache, unrelated container or image is ever removed. SIGKILL
and host crashes cannot be trapped: use the manifest/container prefix to recover.

Subscribers run `mosquitto_sub` in the client container with a PTY so debug SUBACK
lines are flushed. They wait for **received SUBACK** before publishing. Hex payload
format `%x` preserves exact bytes; `%U` timestamps are captured by the MQTT client,
not by the host's pipe reader. `MSG:` is a literal prefix (`@` has special meaning
in Mosquitto formats). The current TSV helper assumes test topics contain no tabs
or newlines; malformed records fail rather than being accepted as missing traffic.
Stack startup also waits for the bridge's own subscription-acknowledgment log
once per subscribing session, after `/readyz`: connected alone does not prove
SUBACK. Output-only sessions and repeated logs from one session cannot satisfy
another ingress session's barrier. Missing acknowledgments fail within 20 seconds.
`python3 tests/e2e/check-startup.py` checks this barrier with test doubles (no brokers).
All waits check a condition with a deadline. Short negative-observation windows
fail upon any extra message; they are not startup/delivery synchronization sleeps.

## Scenarios and explicit interpretations

- **T1:** B1→B2→B3→B4→B5. Exact unchanged topic and byte strings `2>1>hello`
  on B3 and `4>3>2>1>hello` on B5, no extra delivery.
- **T2:** overlapping `sensors/+/temp` and `sensors/#` subscriptions: kitchen
  exactly once on both destinations, deep only on B3. An ordered matching barrier
  follows the negative case. Exact full transcripts reject duplicates, not merely
  excess counter totals. This caught duplicate input deliveries from overlapping
  subscriptions; the product now reduces covered filters. No deduplication is
  added to the harness and no broker option suppresses the symptom.
- **T3:** 50 numbered messages, `5/2s`, queue 200. All arrive in order, zero drops,
  no shedding WARN, matching status/metrics. Every contiguous arrival interval
  obeys the smooth token-bucket envelope, with explicit 30ms timestamp/transport
  tolerance (less than one tenth of a token, not one extra message). Delay counts
  must be positive and agree with metrics.
- **T4:** `1/5s`, queue 3. Send 1..20 back-to-back, then wait for actual delivery of
  `1,18,19,20` and an empty queue before sending 21..23. Full expected transcript is
  `1,18,19,20,21,22,23`, exactly 16 drops, a last-drop timestamp in the overflow
  phase, and rate-limited shedding start/stop WARNs with matching totals.
- **T5:** a three-broker chain, one restart plus three repeats in the **same app
  process**. Each cycle confirms live traffic, stops B2, sees readiness 503, fills
  its disconnected queue with five messages, restarts, sees readiness 200 and
  verifies every drained byte in order and exactly one increment of `connects`.
  Health and process survival are sampled continuously (50ms poll backoff, plus
  bounded HTTP/engine latency). Every sample must be alive/200; sampling cannot
  prove the absence of an arbitrarily short between-sample failure. The stop is
  between acknowledged deliveries, not inside a QoS1 in-flight transaction where
  duplicates are legal. There are no duplicate-count allowances in the drain.

Production reconnect uses full jitter, up to 60s, and only resets after 30s of
stable connection. Each T5 recovery therefore allows 65s, but the aggregate suite
watchdog still applies. Four total cycles exercise recovery against a real broker;
the 50-cycle no-leak proof belongs to the reconnect unit test. A timeout must be
reported, not hidden by rerunning, restarting the app, or changing its backoff.

## C11b checkpoint: status, logs, and counter authority

T12 runs authenticated fan-out traffic with one congested destination. It compares
exact subscriber transcripts to live socket counters and Prometheus metrics,
checks TOTAL against row sums, and verifies snapshot/restart all-time totals. It
then disables HTTP and inspects the application's Linux socket inodes to prove
there are no TCP listeners; checks Unix permissions; rejects unknown/oversized
requests; checks every response for the runtime password; and forwards new traffic
after those requests. The initial opt-in HTTP listener is explicitly accounted for.

T13 runs authenticated traffic at info, debug and trace. Clean shutdown closes
each log before assertions: no per-message events at info, exactly one ingress
and egress event per message at debug/trace, payloads only at trace, and no generated
password in the complete log at any level. The current binary has text logging,
not a `--log-format` option; scenarios inspect its actual text fields. Runtime passwords/configs remain in the private artifacts
directory and must never be uploaded or committed.

T1-T5 now check exact matched/forwarded/drop counters before their supplemental
quiet-window checks. `rule_counts` also compares all-time rule totals to metrics.
Subscriber exit errors explicitly report EARLY EXIT, return code, phase, lifetime
bound (480 seconds), and log path rather than disguising expiration as lost traffic.
`python3 tests/e2e/check-audits.py` exercises these regressions using test doubles.

T6 uses a runtime password file and `${MQTTX_B4_PW}`; valid credentials forward,
bad credentials produce a named probe failure and broker-confirmed retries with
rate-limited application errors, while health survives. T7 reads actual Mosquitto
connection IDs for two private ingress sessions versus one shared session. T8
checks self, aliased-endpoint, three-hop and growing-topic cycle rejection offline.

T9 generates a CA, unrelated CA and server/client identities at runtime in a
container (the `rust:1-bookworm` image supplies OpenSSL). Traffic crosses server
TLS to mutual TLS; a wrong CA must report `tls-failure`, not timeout. A missing
client identity is independently rejected by the broker. Its probe classification
is printed as a diagnostic: the current product can report `unreachable` for this
TLS 1.3 rejection; this is not a passing TLS-classification assertion.

T10 verifies fresh retained replay under `site1/` and subscriber-observed QoS
0/1/2. T10b verifies retained `edge1:value`, then a zero-byte clear. Fresh
`mosquitto_sub --retained-only` clients query B2's retained state before and after
the clear: exactly the retained value, then zero messages. After each SUBACK, a
non-retained barrier published directly to B2 terminates that client. Mosquitto
queues retained replay before this later publication; normal client exit and
reader EOF close the transcript, not a quiet window or SUBACK alone. A separate
fresh ordinary subscriber sees only an ordered barrier, never the cleared topic.
T11 keeps a live second route flowing during SIGHUP while a six-message burst
uses a paced destination (`1/1s`, queue 30), tightened to `1/2s` on reload. No
broker is stopped and no connection is broken: the subscriber keeps its original
SUBACK instead of racing reconnection against the bridge's drain. Cumulative
admission precedes SIGHUP; exact transient queue depths are never required. The
new rule takes effect after fresh bridge SUBACK. Terminal assertions check all
six messages in order, matched/forwarded 6, drops 0, positive throttle delay,
and final depth 0. All three bridge sessions have connects=1, corroborated by
each broker's log. The unchanged one-sided token-bucket envelope applies to
subscriber timestamps after the reload acknowledgment; earlier deliveries are
legal under the old policy. The existing delivery deadline is unchanged.

T14 attempts an IPv6 loopback hop. Failures print an explicit SKIP, not a fake
PASS, and do not fail the suite (ownership cleanup errors still fail normally).

## T8b: the nasty loop

T8b is discovered by default. It promotes the original single-seed diagnostic;
`check-loop-seed.py --binary PATH` now delegates to `run.sh T8b`. Six **isolated**
stacks (three phases, each ordinary and retained) have overlapping observation
windows within T8b's separate soak budget. Every case still
gets at least 60 seconds; no shortened windows, retries, or shared broker state.
The driver owns all child stacks, including interrupted/partial setup.

- **Containment:** exactly one QoS1 seed in a `#` cycle, `--allow-loops`, both
  brokers `20/1s`, queue 3. Zero queue drops and sampled total depth at most one.
- **Saturation:** 64 QoS1 inputs per broker per sampling round (no more than one
  round per second), on the same topic. Each burst exceeds the 20-token initial
  capacity plus 3 queue slots, even before circulation. The actual workload must
  produce strictly increasing drops at the 20/40/60-second checkpoints; intended
  input rate is not the oracle. Each directional queue stays at most three.
- **Growing topic:** one seed, 4096-byte `topic_prefix` on both hops, default
  65535-byte protocol cap. Exactly 15 total publishes then one length rejection
  (65545 bytes), an empty queue, and the guard's ERROR, stable at all three
  checkpoints. `--allow-loops` bypasses static detection, **not** this guard.

Every case records counters/resources to `samples.jsonl` **before** asserting,
and writes a `summary.json` on success. The ceiling per side is 20-token burst +
20/second with 30ms slack; positive progress at all three checkpoints rules out
an inactive cycle, without a minimum-throughput claim. RSS growth is capped at
32 MiB and CPU at one CPU-second per elapsed wall second + one second slack.
Live Unix status has a two-second deadline. Every case remains connected/alive
through its observation and exits successfully on SIGTERM within the configured
one-second drain plus one second scheduler/engine allowance. These latency and
resource limits are explicit operational budgets, not load-independent proofs.
Process success excludes crash/OOM termination; image mode also checks OOMKilled.
Sampling does not prove absence of arbitrarily brief between-sample excursions.

Both fixed-topic phases assert positive `suspected_loop` on each session and
exactly one detector **WARN event per session/topic** across the entire run,
not one per message. INFO counters and unrelated WARN fields cannot count.
Growing topics intentionally change identity; their oracle is the length guard,
not repeated-topic correlation. Retained injection uses MQTT v5 retain; the
bridge preserves it as in T10, and every case starts with fresh broker state.

Teardown uses `rm -f -v` and checks each owned container's inspected anonymous
volume names are gone. One-shot password/TLS generators and image-mode help,
probe and status clients also use explicitly named containers with `rm -f -v`
in `finally`, including command failure, timeout and interruption. These transient
helpers are removed even with `--keep`; only scenario stacks are retained.
The final suite check compares **both container and full volume-name
inventories** (named and anonymous) with baselines captured **before image build,
help and pull prerequisites**, preserving unrelated caches; it fails
on any difference. Run the suite on an isolated build host, not concurrently with
other volume-creating jobs. `--keep` manifests include owned volumes; manual
cleanup must also use `rm -f -v`. No broad volume prune is used.

`python3 tests/e2e/check_volumes.py` tests every one-shot call site and injected
prerequisite/scenario leaks with engine doubles; the canonical fixture CI gate
runs it too. `--source /path/to/old/tests/e2e` supplies a pre-fix implementation
for red proof. `--live` additionally exercises real image-declared volumes on
success, nonzero exit and timeout; it checks the full inventory after each call.

Regression commands (the cleanup test uses a real image-declared volume):

```sh
python3 tests/e2e/check-loop-harness.py warnings
python3 tests/e2e/check-loop-harness.py cleanup
python3 tests/e2e/check-loop-harness.py contracts
python3 tests/e2e/check-loop-harness.py budgets
python3 tests/e2e/check-loop-harness.py ports
# --module PATH accepts an older module for red proof.
# contracts uses test doubles for the raw socket Report (no CLI-only source field)
# and checks the prefix's required level boundary without changing its byte length.
```

## Extending without changing run.sh

Add `scenarios/T6_description.py` (unique numeric ID, optional suffix as in T10b) exporting `run(stack)`.
Discovery is numeric and automatic. Use `lib.py`'s `Stack`, `wait_for`, `require`,
`chain`, and `transcript`; `lib.sh` owns shell prerequisites. `Stack.setup` takes
broker count, rule dictionaries and per-broker policy overrides; `subscribe`,
`publish`, `status`, `cli_status`, `metric`, and broker stop/start helpers are
available. Raise an exception on failure. The driver owns collection and teardown
in `finally`, so scenarios must not own a second cleanup path. Extend the helper
API for new auth/TLS fixtures rather than exposing credentials in command output.

To exercise harness control paths (including actual image mode):

```sh
python3 tests/e2e/check-harness.py --binary "$PWD/target/debug/mqttxchange" \
  --no-http-binary "$PWD/target/debug/mqttxchange-nohttp"
```

This checks standalone discovery, retained stack, signal/deadline cleanup, fail-closed
feature detection, exact-transcript rejection, failure logs, and default image
mode. The deadline-only regression can also run without starting a broker:
`python3 tests/e2e/check-deadline.py`. One green full-suite run is the worker's
acceptance evidence; independent repeatability runs belong to the operator.
