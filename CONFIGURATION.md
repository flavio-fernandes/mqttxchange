# Configuration

## Offline command

```
mqttxchange --brokers examples/brokers.example.yaml --rules examples/rules.example.yaml --check
```

`--check` validates both files without opening network connections, prints
`config OK: N brokers, M rules`, warnings, and positioned field provenance, then
exits 0. Errors go to stderr and exit 1. `--version` reports the package version.
`--log-level error|warn|info|debug|trace|off` controls diagnostics; when omitted,
`RUST_LOG` supplies the filter (default `info`). No additional runtime flags exist
yet; omitting `--check` reports that the runtime is not implemented.

Each path is selected independently: explicit flag, then `MQTTXCHANGE_BROKERS` or
`MQTTXCHANGE_RULES`, then `./brokers.yaml` or `./rules.yaml`, then the corresponding
file in `$XDG_CONFIG_HOME/mqttxchange`, then `/etc/mqttxchange`. Explicit/environment
paths do not silently fall back if unreadable. An unset XDG variable skips that
location. Relative config and indirect/TLS file paths are relative to the process
working directory.

## Schema

Roots are a bare list or a mapping containing only `brokers:` / `rules:` with a
list. Unknown fields, duplicate YAML keys, wrong types and missing required fields
are errors. Explicit null is not an omitted field. No scalar type coercion occurs
for literals; in particular a quoted port is not an integer.

Broker fields:

| Field | Meaning/default |
|---|---|
| `name` | Required unique `[A-Za-z0-9][A-Za-z0-9_.-]{0,63}` reference |
| `host` | Required nonempty DNS name, IPv4 or bare/bracketed IPv6; no URL |
| `port` | Integer 1–65535; defaults to 1883, or 8883 with TLS |
| `username`, `password` | Optional redacted, non-serializable credentials |
| `unique` | Boolean, default false; per-reference session allocation |
| `throttle` | `none` / `unlimited` (default), `N/duration`, `N per duration`, or bare duration (N=1) |
| `queue` | `none` / `unlimited` (default), or a positive integer |
| `tls` | `true` (system roots), or a strict options mapping |

TLS options: `ca_file`, `client_cert`, `client_key` are optional readable regular
file paths; client cert and key must be paired. `insecure_skip_verify` defaults to
false; true warns loudly and conflicts with `ca_file`. Checks do not parse PEM or
establish TLS connections yet. Explicit `tls: false` is not supported: omit TLS.

Durations require a positive decimal number (up to nine fractional digits,
representable at nanosecond precision), optional space, and one of these
case-insensitive units:

* `ms`, `msec`, `msecs`, `milli`, `millis`, `millisecond`, `milliseconds`
* `s`, `sec`, `secs`, `second`, `seconds`
* `m`, `min`, `mins`, `minute`, `minutes`
* `h`, `hr`, `hrs`, `hour`, `hours`

Count and queue must be positive integers. Zero, overflow, unknown units and
malformed expressions fail. Unlimited queue means no user limit, not a promise of
unbounded runtime memory. Pacing with keep-newest queues trades delivery for
freshness; a later runtime may shed acknowledged messages under congestion.

Rules require string `in`, `out`, `topic`. Optional string `prefix` prepends payload
bytes; `topic_prefix` prepends topic levels (both default empty). A nonempty topic
prefix must end in `/` and contain no wildcard or NUL. Topic filters must be
nonempty UTF-8 without NUL. `+` occupies a whole level; `#` occupies the last whole
level. `?` is literal, never an alias for `+`.

Unknown broker references suggest the nearest existing name. Duplicate
`(in,out,topic,topic_prefix)` rules are errors even if payload prefixes differ.
Immediate self-loops compare normalized host and effective port, not broker names;
a nonempty topic prefix is required to allow the same endpoint. Multi-hop cycle
analysis is not implemented in this phase.

## Sources and secrets

Every scalar field in either file supports whole-value `${VARIABLE}` or
`file:/path`. An unset environment variable is fatal. Partial interpolation is
rejected. Resolution is one-pass: a value containing a second reference remains
literal. String fields remain strings; numeric/boolean fields are parsed after
resolution. Resolved errors name the originating variable/file and failed field.

`file:` reads UTF-8 and strips exactly one trailing LF or CRLF. A target must be a
regular file, never world-writable. Username/password targets must additionally
have mode 0600 or 0400 and belong to the effective running UID. These checks use
the opened descriptor; systems without Unix permission support fail closed.
Neither credential values nor raw parser errors appear in logs or check output.
Provenance prints `literal`, `env:VARIABLE`, or `file:/path` at the original YAML
coordinate; source metadata contains supplied fields (defaults are documented
above, not reported as if they appeared in YAML).

Warnings permit startup: incomplete username/password pairs, explicit queues
without pacing, unused unique brokers, names differing only by case, literal
passwords in group/world-readable config files, unusual port/TLS combinations,
and disabled TLS verification. Every diagnostic carries file:line:column.

## Current event inventory

* `info`: `configuration validated; offline check complete`, with broker/rule counts.
* `warn`: `configuration warning; startup permitted`, with a positioned diagnostic.
* Errors: the CLI prints a single `error:` diagnostic and exits 1.

Structured tracing events carry `broker`, `session`, `rule`, `topic`, `bytes`, and
`dir` (empty when not applicable to a configuration event). There are no message
payloads or credential values at any logging level. A check emits lifecycle events
once and terminates, so no repeat suppression or runtime counters are needed yet.

## Contributor verification

Run `scripts/ci-local.sh all`: formatting, strict Clippy, locked tests, then the
explicit `e2e: no tests yet` placeholder. Individual `lint`, `test`, and `e2e`
modes are also available. Every mode ends with a PASS/FAIL line. `Cargo.lock`
pins dependencies and the minimum supported Rust version is 1.88.

`scripts/check-examples.sh` demonstrates the same CLI with the committed examples
and a generated invalid port, asserting exit codes 0 and 1 respectively.
