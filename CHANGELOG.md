# Changelog

All notable changes to mqttxchange are documented here, grouped for users in
Keep a Changelog style. This first release records the features and fixes merged
into main; it is not a roadmap.

## [0.1.2]

### Fixed

- **`packaging/install.sh` could not complete a single documented run as an
  unprivileged operator.** Three independent defects, all found by running it in a
  throwaway VM against real systemd 252, and all invisible to the container suite:
  - `groupadd` and `useradd` were required by name, but they live in `/usr/sbin`,
    which a non-root `PATH` omits on Debian and its derivatives. The run aborted at
    `stage=prerequisites` with `missing required command: groupadd` on a host that
    has it. Both are only ever invoked through `as_root`, where sudo's `secure_path`
    finds them, so the check was testing the wrong `PATH` entirely.
    `packaging/uninstall.sh` had the same defect for `userdel`/`groupdel`, behind
    `--remove-user`.
  - The configuration directory is `0750 root:<group>`, so the invoking user cannot
    stat inside it. Existence was tested unprivileged, reported live config as
    absent, took the seeding branch, and the privileged `ln` then failed with
    `ln: failed to create hard link: File exists` at `stage=configuration` — breaking
    the documented promise that re-running preserves operator YAML.
  - No build tool was ever checked, although `--dry-run` printed that it required
    them. The TLS backend compiles C and assembly, so a machine with only a Rust
    toolchain reached `stage=build` and died inside cargo with a cmake or cc error
    naming no package.

  The container suite passed throughout: its tests run as root with `/usr/sbin`
  injected into `PATH`, so it is structurally blind to the unprivileged path that
  `DEPLOY.md` tells operators to use.

- **The README still said the container image targets x86-64.** Native `linux/arm64`
  images landed in 0.1.1 and `DEPLOY.md` was corrected then, but the README's
  quickstart was missed, so the most-read file in the repository contradicted the
  release it shipped with.

### Added

- The README's install path assumed you were willing to install a Rust toolchain.
  It now also documents building inside a throwaway container and copying the binary
  out, which needs only `podman` or `docker`. The extracted binary is statically
  linked against musl and carries `http-metrics`, so it is the better one to copy to
  another machine.

- **An `Install` section in the README.** The only route to a binary the README
  described was the Compose demo, and it then showed `mqttxchange explain …` without
  ever saying how that binary reached `PATH`. There are no prebuilt binaries and no
  published crate, so it now says to build from source and names the prerequisites.

### Changed

- The `e2e` runner pin is explained by scope rather than by a blanket claim about
  Ubuntu 26.04. The `EACCES` on Mosquitto's config open is specific to that
  harness's rootless Podman; the Docker-based `image` and `quickstart` jobs run
  Mosquitto under Compose on `ubuntu-latest`, already 26.04, and pass. The pin
  stays, and the comment no longer cites an operator file absent from the repository.
- `CONFIGURATION.md`'s contributor-verification list, which `MQTT-SESSIONS.md`
  cites as the authority for what `scripts/ci-local.sh all` runs, omitted the
  packaging and quickstart steps and so implied a toolchain-only run.
- `CONTRIBUTING.md` and the pull-request template now spell Clippy with `--locked`,
  matching CI and `scripts/ci-local.sh`.
- **CI no longer runs the whole gate twice for every pull request.** `on: push:` had
  no branch filter, so a push to a PR branch started all nine jobs once for the push
  and once for `pull_request`, on separate runners that the concurrency group cannot
  collapse because their `github.ref` differs. That doubled CI minutes per push and
  doubled the exposure to any intermittent failure — a duplicate run hung in `e2e`
  for over half an hour while the `pull_request` run of the same commit went green,
  and the hung duplicate alone left the pull request showing an unfinished check.
  `main` and `v*` tags keep their own run.
- The four GitHub Dependabot advisories against `rustls-webpki` 0.102.8 were
  re-verified against the published sources and dismissed as `not_used`. They are
  the copy `rumqttc` carries for its `Error::WebPki` variant alone; the active
  verifier is `rustls-webpki` 0.103.17, at or beyond every patched version. No
  dependency moved, `deny.toml` records the evidence, and `cargo deny` still
  enforces the same advisories through its ignore list.

## [0.1.1]

### Fixed

- **`packaging/install.sh` could never complete as an unprivileged user on systemd
  237**, the oldest supported target. `systemd-analyze verify` was the only systemd
  call in the script not run through `as_root`; on 237 that tool initialises a
  manager and creates a cgroup under the caller's session scope, which a normal
  user cannot do, so the installer aborted at candidate-validation with
  `Failed to initialize manager: Permission denied`. Found on a real deployment,
  not in CI: hosted runners and the development VM run systemd 255 and 252, where
  the unprivileged call succeeds.

### Added

- **Native `linux/arm64` container images.** The `Containerfile` selects its musl
  target from BuildKit's `TARGETARCH`, and CI builds both architectures on their
  own native runners. Cross-building and emulation are refused rather than merely
  unused: the build asserts its target matches the host.

### Changed

- The supplied container build now targets amd64 and arm64 natively, each on its
  own architecture, and does not publish an image to a registry; build it locally.
  Builds are per architecture, with no multi-arch manifest or single tag serving
  both architectures.

## [0.1.0]

### Added

- **Configuration:** strict `brokers.yaml` and `rules.yaml`, with unknown-field,
  duplicate and topic-filter validation; whole-value environment and `file:`
  sources, private credential-file checks, and source-aware diagnostics. Offline
  `--check`, `--print-plan`, `explain` and deterministic virtual-clock `simulate`
  let users inspect routing without a broker.
- **Routing:** MQTT 5 client sessions, shared or `unique` per rule reference,
  wildcard matching, fan-out, topic and payload prefixes, and QoS/retain forwarding.
  Covered subscriptions are collapsed without deduplicating rules. Empty retained
  messages remain clears even when a payload prefix is configured. Publish
  admission waits for full QoS 2 subscription grants on ingress sessions.
- **Pacing:** independent ingress/egress token buckets and bounded, keep-newest
  queues, with drop/delay accounting and rate-limited shedding diagnostics.
  Reconnect uses independent jittered backoff; router-owned queues survive outages.
- **TLS:** rustls with system trust, optional CA files and mutual TLS identities;
  local material validation, sanitized failure classifications, and connection
  probing with `--probe`.
- **Lifecycle:** validated SIGHUP reload with identity-based reconciliation;
  unchanged connections, queues and counters are retained where applicable.
  Invalid reloads keep the running configuration. SIGINT/SIGTERM perform bounded
  drain; SIGUSR1 dumps counters and SIGUSR2 resets live counters without erasing
  all-time totals. Linux systemd readiness and watchdog notifications are supported.
- **Status and observability:** read-only Unix status socket and `status` CLI,
  JSON/table views, atomic persisted counter snapshots and labelled offline
  fallback; level-controlled logs and opt-in payload tracing. The optional
  `http-metrics` feature supplies health, subscription-aware readiness, status
  and Prometheus endpoints; post-start listener failure does not stop forwarding.
  Runtime suspected-loop counters/warnings, rewritten-topic limits and negotiated
  MQTT packet limits expose bounded safety checks.
- **Packaging:** systemd 237-compatible service unit, checked source-build
  installer, reload/log helpers, custom service accounts and configuration paths.
  Default uninstall preserves configuration, counter history and the account;
  data purge and account removal are separate explicit options.
- **Containers and development:** static x86-64 musl image build, hardened
  non-root Compose runtime and a self-contained two-broker demo. The container
  scenario harness covers routing, pacing, reconnect, authentication, TLS,
  retained clears, reload, status and loop behavior. The eight-job PR gate
  includes E2E on Ubuntu 24.04, image/quickstart checks and disposable packaging
  tests. A Vagrant development VM provides an explicit full-battery provisioner.

### Known limitations

- Brokers must support **MQTT 5**, including Retain As Published; there is no
  MQTT 3.1.1 fallback. Ingress subscriptions must receive QoS 2 grants.
- **`throttle` + `queue` trade delivery for freshness.** A shed message already
  acknowledged to the source broker may never reach the destination. This is
  not a store-and-forward broker: queues are in memory, sessions use clean start
  and zero expiry, and reconnect abandons already-admitted unacknowledged work.
  `forwarded` counts transport admission, not broker acknowledgement. Even
  nominally unlimited queues have a safety ceiling.
- Parse-time loop detection is **best-effort within a step budget** (128 endpoint
  nodes / 100,000 work units). Incomplete analysis warns but permits startup,
  and some alternating cycles can be missed. The runtime safety net is bounded
  observation plus topic/packet limits, **not general loop prevention**:
  suspected-loop detection can miss loops or flag legitimate traffic, and does
  not drop or deduplicate messages. See [loop behavior](CONFIGURATION.md#runtime-suspected-loops).
- Overlapping subscriptions where neither filter covers the other can still
  produce duplicate arrivals on brokers that deliver per matching subscription.
  A broker may silently discard messages exceeding the advertised receive packet
  limit; mqttxchange cannot count messages it never receives.
- HTTP monitoring has no built-in authentication or TLS; protect it externally
  or bind loopback. Service operation requires Unix. The supplied container build
  targets x86-64 and does not publish an image to a registry; build it locally.
- `--probe` checks connection/authentication/TLS, not topic ACLs or end-to-end
  delivery. A missing mutual-TLS client identity can be classified as
  `unreachable` rather than `tls-failure`. Snapshot persistence records counters,
  not queued messages, and a crash can lose counts since the last snapshot.
- The opt-in live TLS/MQTT Rust suite runs only with `MQTTX_REQUIRE_LIVE=1`, via
  `scripts/live-smoke.sh` or the Vagrant VM, **not in CI**. This is separate from
  the hosted container E2E suite, which includes TLS scenarios. IPv6 E2E can
  explicitly skip when the host does not support it.

Start with the [README quickstart](README.md#quickstart-watch-a-message-cross-two-brokers).
See [configuration](CONFIGURATION.md), [sessions](MQTT-SESSIONS.md),
[deployment](DEPLOY.md), and the [E2E harness](tests/e2e/README.md) for exact contracts.
