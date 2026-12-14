<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/logo-dark.svg">
    <img src="docs/assets/logo.svg" alt="mqttxchange" width="520">
  </picture>
</p>

# mqttxchange

**Move MQTT messages between brokers, the way you'd explain it out loud:** *take whatever shows up
on this topic over here, and publish it over there.*

Two small YAML files, one static binary, and nothing to change on any broker.

> ### 🚧 Status: early development
>
> Working toward **v0.1.0**. There is no published release or container image yet;
> build from source with the quickstart below. `main` is still in development.

## Quickstart: watch a message cross two brokers

From a clone of this repository, with Docker and Compose installed:

```sh
docker compose up --build
```

Or use **`podman compose up --build`** with Podman and a Compose provider installed.
No configuration editing, credentials, host broker, or second terminal is needed.
The bundled `demo` service publishes to broker A and prints the message received
from broker B after mqttxchange changes its topic and payload:

```text
bridged/demo/hello edge:hello
demo: PASS (broker-a -> mqttxchange -> broker-b)
```

Allow several minutes for the **first** Rust/musl build and image downloads.
With images built, the demo is designed to finish within a minute; it waits for
broker health and uses retained QoS 1 delivery rather than a startup sleep.
The demo exits successfully while the bridge and brokers keep running. Ctrl-C
stops the foreground stack; `docker compose down` (or `podman compose down`)
removes its containers. Add `--volumes` to discard persisted status counters.
No broker or metrics port is published to your host. The anonymous, plaintext
brokers are isolated demo services, **not a production security configuration**.

### Container operation

The [Containerfile](Containerfile) builds a static **x86-64 musl** binary with
`http-metrics`, using a multi-stage build and an Alpine runtime. This image targets
x86-64; other architectures need x86-64 emulation or a different build target.
Nothing is pushed to a registry. Compose runs UID/GID **10001**, drops **all
capabilities**, sets **no-new-privileges**, and makes the root filesystem read-only.
These are runtime restrictions: enforce them too if you run the image without Compose.

The default command expects `brokers.example.yaml` and `rules.example.yaml` under
`/etc/mqttxchange`, mounted **read-only**. The Compose examples live in
[`examples/compose`](examples/compose). It also requires:

- A writable **named volume at `/run/mqttxchange`**, UID/GID 10001 and mode 0750,
  for the status socket. Docker and Podman seed a fresh volume with the image's
  directory ownership; this avoids engine-specific tmpfs ownership options.
  Graceful shutdown removes the socket; startup replaces only a confirmed stale
  socket after an unclean exit. Do not share this volume between bridge instances.
- A writable **volume at `/var/lib/mqttxchange`**, owned by UID/GID 10001, for atomic
  status snapshots (`status.yaml`). Compose initializes a named volume from the
  image's owned directory; pre-existing volumes/bind mounts need that ownership.
- The loopback listener **`--metrics-listen 127.0.0.1:9090`**. BusyBox `wget` checks
  `/healthz`; `/readyz` additionally requires active forwarding subscriptions.
  Compose declares this healthcheck explicitly too, since OCI image conversion
  can omit the Containerfile's healthcheck metadata.

Check health without publishing HTTP:

```sh
docker compose exec mqttxchange wget -S -O /dev/null http://127.0.0.1:9090/healthz
```

Replacing the image command replaces **all** defaults; preserve the listener and
both status paths, or update the healthcheck/mounts accordingly. Use a directory
mount for configs so atomic host-side config replacements remain visible.
The image contains CA roots for TLS brokers; supply credentials at runtime (see
[Supplying secrets](#supplying-secrets)), never in a build context.

CI runs the existing `tests/e2e/run.sh` against a feature-enabled host binary;
the static image and Compose check run in a **separate job**. Dependency advisory,
license and source checks (`cargo deny --locked check`) run weekly and on manual
dispatch, not on every PR.

## Why you might want it

- **It is just an MQTT client.** You never need admin rights on the brokers you are bridging — a
  username and password is enough. That means you can bridge a broker you don't own.
- **It won't melt the far end.** If the other side is a Raspberry Pi, someone else's server, or a
  cloud plan with a message quota, say `throttle: 10/6s` and give it a `queue`. Under a flood it
  keeps the **newest** messages and drops the stale ones, which is almost always what you actually
  wanted.
- **You can test your config without a broker.** `mqttxchange explain --topic home/kitchen/temp`
  tells you which rules match and exactly what comes out the other side. `simulate` runs your whole
  config, throttles and all, on a virtual clock — so you can put it in your own CI.
- **It tells you what it's doing.** Clear logs at the level you ask for, and `mqttxchange status`
  for a live table of what every rule has forwarded, throttled and dropped.
- **It survives the network.** Every connection reconnects on its own with backoff, resubscribes,
  and drains what it buffered while the link was down.
- **It's written in Rust**, which here means two specific things rather than a buzzword: it sits on
  a few MB of RAM and near-zero CPU while forwarding, so it's at home on a small VM or a Pi; and
  there's no garbage collector, no runtime to install, and no `unsafe` anywhere in it.
- **It's boring to run.** `systemd` with a watchdog and `SIGHUP` reload on a plain VM, or a
  container with `podman compose up`. Same binary either way.

## How you configure it

Two files. `brokers.yaml` says *where*:

```yaml
brokers:
  - name: edge                     # a friendly name, used by the rules below
    host: broker-a.invalid         # DNS name, IPv4, or IPv6
    port: 1883                     # optional, default 1883

  - name: hub
    host: 198.51.100.10
    username: bridge
    password: ${MQTTX_HUB_PW}      # from the environment, never in the file
    throttle: 10/6s                # at most 10 messages per 6 seconds
    queue: 200                     # hold the newest 200 while throttled, drop the rest

  - name: cloud
    host: broker.example.invalid
    port: 8883
    tls: true
    password: file:/run/secrets/cloud.pw
```

### Supplying secrets

Every scalar field in either YAML file accepts these three forms:

| Form | Example | Meaning |
|---|---|---|
| Literal | `host: broker-a.invalid` | Use the value as written; avoid literal credentials. |
| Environment | `password: ${MQTTX_HUB_PW}` | Look up the whole value; an unset variable is fatal. |
| File | `password: file:/run/secrets/cloud.pw` | Read the value from a local UTF-8 file. |

The secret file contains **the secret and nothing else**: no quotes, no `key=value`,
no YAML. Exactly **one trailing newline** (LF or CRLF) is stripped, so
`printf '%s\n'` and an editor that adds a final newline both work. Other whitespace
is preserved. References are resolved once, not recursively; `pre${VAR}post` is
not supported. See the [reference rules and exact diagnostics](CONFIGURATION.md#sources-and-secrets)
and the [example secret-file layout](examples/secrets/README.md).

Every `file:` target must be a regular file and **not world-writable**. Files used
for `username` or `password` must additionally be **0600 or 0400**, owned by the
process's effective user. A violation is **fatal at startup** (and in `--check`);
the error identifies the YAML field and the offending file. Mode 0644 is not safe
enough, even if the containing directory is private.

With `/run/secrets` already created and writable by the account that will run
mqttxchange, and `MQTTX_CLOUD_PW` set in your shell, these **three commands** create
the file above. In Bash, `read -r -s -p 'Cloud password: ' MQTTX_CLOUD_PW` lets you
enter it without putting it in shell history; do not enable shell tracing.

```sh
install -m 600 /dev/null /run/secrets/cloud.pw
(umask 077; printf '%s\n' "${MQTTX_CLOUD_PW:?set MQTTX_CLOUD_PW first}" > /run/secrets/cloud.pw)
chmod 600 /run/secrets/cloud.pw && chown "$(id -u):$(id -g)" /run/secrets/cloud.pw
```

For the deliberately non-secret example `MQTTX_CLOUD_PW=example-not-a-real-password`,
the whole file and its bytes are:

```text
$ cat /run/secrets/cloud.pw
example-not-a-real-password
$ od -An -tx1 /run/secrets/cloud.pw
 65 78 61 6d 70 6c 65 2d 6e 6f 74 2d 61 2d 72 65
 61 6c 2d 70 61 73 73 77 6f 72 64 0a
```

The final `0a` is the trailing newline. A file with **no trailing newline** is
equally valid; only one is stripped. Do not display a real secret this way.

- `"example-not-a-real-password"` is wrong: the quotes become part of the secret.
- `password=example-not-a-real-password` or YAML `password: example-not-a-real-password`
  is wrong: the assignment or wrapper becomes part of the secret, not metadata.

These commands replace an existing file's contents. If provisioning as an
administrator for a different service account, use that account's UID/GID in
`chown`, not the administrator's. `/run` is volatile: provision again after reboot.

#### systemd: environment delivery

For `password: ${MQTTX_HUB_PW}`, a system service can read an environment file:

```ini
[Service]
User=mqttxchange
EnvironmentFile=/etc/mqttxchange/mqttxchange.env
```

That file uses **`MQTTX_HUB_PW=...` assignments**, unlike a raw `.pw` file. Populate
it privately using systemd's environment-file quoting rules; protect it with
`chmod 600` and `chown root:root` (the system manager reads it before switching
users). Do not paste credentials into the unit. A unit that contains credentials
would also need mode **0600**, but that is not sufficient protection: unit
properties/environment can be exposed through systemd's management interfaces.
Prefer `file:` delivery when that exposure is unacceptable. For a user service,
the environment file must instead be owned/readable by that user's manager.

#### Containers: mounted-file delivery

With a locally built image named `localhost/mqttxchange:local` whose entrypoint is
`mqttxchange`, and your real config files in the current directory:

```sh
podman secret create cloud ./cloud.pw
podman run --rm --user 0:0 \
  --secret cloud,target=cloud.pw,uid=0,gid=0,mode=0600 \
  -v "$PWD/brokers.yaml:/config/brokers.yaml:ro,Z" \
  -v "$PWD/rules.yaml:/config/rules.yaml:ro,Z" \
  localhost/mqttxchange:local --brokers /config/brokers.yaml --rules /config/rules.yaml --check
```

The secret lands at **`/run/secrets/cloud.pw`**, matching the YAML above. Set both
`--user` and the secret's `uid`/`gid` to the image's service UID/GID when running
non-root. Set `mode=0600` explicitly: a default 0444 mount fails the credential
check. This file mount does **not** supply `${MQTTX_HUB_PW}`; supply that variable
separately, or change that broker to its own `file:` secret. The image is a local
build prerequisite, not an already-published release.

#### Offline proof: values stay private

This minimal input demonstrates all three source labels. `file:cloud.pw` is relative
to the **process working directory**, not the YAML file's directory:

```yaml
brokers:
  - name: cloud
    host: broker-a.invalid
    username: ${MQTTX_HUB_USER}
    password: file:cloud.pw
```

With `rules.yaml` containing `rules: []`, `MQTTX_HUB_USER` set and `cloud.pw`
created with the three commands above (substitute `cloud.pw` for the absolute
path), the transcript is:

```text
$ mqttxchange --brokers brokers.yaml --rules rules.yaml --check --log-level off
config OK: 1 brokers, 0 rules
brokers.yaml:2:3: brokers: literal
brokers.yaml:2:9: brokers[0]: literal
brokers.yaml:3:11: brokers[0].host: literal
brokers.yaml:2:11: brokers[0].name: literal
brokers.yaml:5:15: brokers[0].password: file:cloud.pw
brokers.yaml:4:15: brokers[0].username: env:MQTTX_HUB_USER
rules.yaml:1:8: rules: literal
exit=0
$ chmod 644 cloud.pw
$ mqttxchange --brokers brokers.yaml --rules rules.yaml --check --log-level off
error: brokers.yaml:5:15: brokers[0].password: credential file: requires mode 0600 or 0400 and ownership by the running user (source: file:cloud.pw)
exit=1
```

`exit=` records the shell exit status. No username or password value appears;
`--log-level off` only removes lifecycle logs, not validation errors or provenance.
Restore `chmod 600 cloud.pw` and ownership by the running user to fix this error.
[`scripts/check-secrets.sh`](scripts/check-secrets.sh) generates disposable values,
asserts both statuses and checks that neither credential appears in the output.

### Routing rules

`rules.yaml` says *what*:

```yaml
rules:
  - in: edge
    out: hub
    topic: home/+/temperature      # standard MQTT wildcards: + and #

  - in: edge
    out: cloud
    topic: sensors/#
    topic_prefix: "site1/"         # published as site1/sensors/...
    prefix: "edge1:"               # prepended to the payload
```

Every field in either file can be written as `${SOME_VAR}` or `file:/path/to/value`, so nothing
secret has to live in the config. A variable that isn't set is a startup error, never a silent
empty string.

QoS and the retain flag pass through untouched — what goes in is what comes out.

### Test it offline

No broker needed. `explain` shows what every rule does with one message, and why:

```text
$ mqttxchange explain --topic home/kitchen/temp --payload 21.5
MATCH    rule[0]  edge -> hub  topic home/+/temp
  out topic    site1/home/kitchen/temp  (topic_prefix "site1/")
  out payload  edge1:<payload>  (prefix 6B + payload 4B = 10 bytes)
...
```

`simulate --input traffic.txt` replays timed messages through the real throttles and
queues on a virtual clock. It prints what each broker would receive, in order, and what
would be dropped and why. The output is deterministic, so you can diff it in your own
CI. See [CONFIGURATION.md](CONFIGURATION.md#offline-dry-runs-explain-and-simulate).

## Planned for v0.1.0

Strict YAML config with line-accurate error messages · per-broker `throttle` and keep-the-newest
`queue` on both the receiving and the sending side · `unique` sessions when you want a rule to have
its own connection · TLS, including mutual TLS · automatic reconnect with backoff and resubscribe ·
`SIGHUP` config reload without dropping connections · `explain` and `simulate` · `status` over a
local read-only socket, plus optional Prometheus metrics · best-effort loop detection at config
parse · `systemd` unit with watchdog, and a container image.

## Why not just…

- **Mosquitto's built-in bridge** — it's good, and if you own the broker and only need plain
  forwarding, use it. But it lives in the broker's own config, needs admin access and a reload,
  exists only on Mosquitto, and has no rate limiting or queue policy.
- **Node-RED** — excellent when you want a visual flow and transformation logic. Heavier: a
  runtime, a GUI, and a flow file to version.
- **`mosquitto_sub | mosquitto_pub` in a shell loop** — everybody starts here. It's where the
  reconnect handling, the rate limiting and the "which rule matched?" question come from.

## License

MIT. See [LICENSE](LICENSE).
