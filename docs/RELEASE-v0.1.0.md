# mqttxchange v0.1.0

mqttxchange moves messages between MQTT brokers as an ordinary client: subscribe
here, publish there. Two YAML files describe the brokers, routing and pacing;
no broker-side bridge configuration or administrator access is needed.

## 60-second quickstart (after the first build)

Clone this repository and check out `v0.1.0`, then, with Docker and Compose installed:

```sh
docker compose up --build
```

Podman users can use `podman compose up --build` with a Compose provider installed.
The first Rust/musl build and image downloads take longer; with images built, the
bundled demo is designed to finish within a minute. It needs no configuration
editing, credentials, host broker or second terminal. Expected demo output:

```text
bridged/demo/hello edge:hello
demo: PASS (broker-a -> mqttxchange -> broker-b)
```

The demo exits while the bridge and two brokers remain running. Ctrl-C stops the
foreground stack; `docker compose down --volumes` removes its containers and
persisted demo counters. No broker or metrics port is published to the host.
These isolated, anonymous plaintext brokers are a demo, not production security.

## Highlights

- Strict YAML with environment/file sources and private credential-file checks;
  offline validation, routing explanation and deterministic virtual-clock simulation.
- MQTT 5 routing with QoS and retain forwarding, retained clears, fan-out,
  topic/payload prefixes, shared or unique sessions and reconnect with jittered backoff.
- Per-direction token-bucket pacing and keep-newest queues with explicit shedding
  counters, rather than letting a slow destination consume unbounded memory.
- rustls server TLS and mutual TLS, configuration validation and connection probes.
- SIGHUP reload, bounded shutdown drain, systemd watchdog integration, persisted
  counters, local status CLI/socket and optional HTTP/Prometheus observability.
- Source-build service installation and safe-by-default uninstall; hardened
  non-root Compose runtime, a container scenario suite and a Vagrant development VM.

## Read these limits before deploying

- Brokers **must support MQTT 5**, including Retain As Published; ingress
  subscriptions must grant QoS 2. There is no MQTT 3.1.1 downgrade.
- **`throttle` + `queue` trade delivery for freshness.** A shed message already
  acknowledged to its source broker may never reach its destination. This is
  not a store-and-forward broker: queues are not durable, sessions are clean-start
  with zero expiry, and reconnect abandons admitted but unacknowledged work.
  Forwarded counters measure admission, not broker ACKs.
- Parse-time loop analysis is best-effort within a step budget. Its runtime net
  consists of bounded suspected-loop observation and topic/packet limits, not
  guaranteed prevention. Loop warnings do not block or deduplicate traffic;
  missed loops and false positives are possible. Some overlapping subscriptions
  can also cause duplicate arrivals. Oversized messages discarded by a broker
  before delivery cannot be counted by the bridge.
- HTTP monitoring has no built-in TLS or authentication: bind loopback or protect
  it externally. Service operation requires Unix. The supplied container build
  targets x86-64; build locally rather than assuming a published registry image.
- `--probe` is not an ACL or end-to-end delivery test. Missing mutual-TLS identity
  rejection can report `unreachable`. Counter snapshots do not persist messages,
  and crashes can lose counts since the last successful snapshot.
- The opt-in live TLS/MQTT Rust suite requires `MQTTX_REQUIRE_LIVE=1` through
  `scripts/live-smoke.sh` or the Vagrant VM; it does **not** run in CI. The separate
  hosted E2E suite does include TLS scenarios. IPv6 E2E explicitly skips on hosts
  without support.

## Install on a Linux service host

Use the reviewed source checkout on the destination machine or a matching ABI
build environment. Install Rust 1.88 or newer, a C compiler/linker, CMake, Git and
CA certificates; the installer does not install Rust. From the checkout:

```sh
packaging/install.sh --dry-run
packaging/install.sh --config-dir /etc/mqttxchange
```

The systemd baseline is 237. The installer builds from source and installs the
binary at `/usr/local/bin/mqttxchange`, configuration under `/etc/mqttxchange`,
and the unit at `/etc/systemd/system/mqttxchange.service`. It validates and probes
as the service account before activating the candidate. On a fresh installation,
the seeded placeholder examples deliberately fail until you supply real reviewed
broker/rule configuration and runtime credentials. Do not commit those values.
A successful install/probe still needs a controlled end-to-end traffic check.

Default `packaging/uninstall.sh` removes the service and executable but preserves
configuration, state and the account. `--purge` deletes configuration and counter
history; `--remove-user` separately removes the service account. Installation and
removal are not transactional rollback mechanisms.

Read `DEPLOY.md` and `CHANGELOG.md` in the tagged checkout for the complete
installation, accounting and compatibility contracts.
