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
> The design is settled and the code is landing piece by piece toward **v0.1.0**. It is not usable
> yet — there is no release to install, and `main` is a work in progress. The configuration
> format below is final, so if the idea is useful to you, the shape of it won't move under you.
>
> Watch the repo if you'd like to know when v0.1.0 ships.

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
