# mqttxchange v0.1.1

A packaging and portability release. No behaviour change in the bridge itself: the
routing, pacing, TLS and status code is identical to v0.1.0.

## Fixed: the installer could not finish on systemd 237

`packaging/install.sh` aborted at candidate-validation for any unprivileged user on
systemd 237 — the oldest supported target — with:

```text
Failed to create /user.slice/.../init.scope control group: Permission denied
Failed to initialize manager: Permission denied
```

`systemd-analyze verify` was the only systemd call in the script not run through
`as_root`. On 237 that tool initialises a manager and creates a cgroup under the
caller's own session scope, which a normal user cannot do.

**If you tried v0.1.0 on an older distribution and the install failed there, this is
why, and this release fixes it.** The fix changes nothing about what is verified: the
candidate unit, with the staged binary path, is still checked before anything is
installed.

It could not have been caught by CI or the development VM, which run systemd 255 and
252 respectively — there the unprivileged call simply works. It took a real deployment.

## Added: native linux/arm64 images

The `Containerfile` now selects its musl target from BuildKit's `TARGETARCH`, and CI
builds **amd64 and arm64 on their own native runners**. Cross-building and emulation
are refused rather than merely unused: the build asserts its selected target matches
the host architecture.

Measured on native runners: arm64 82 s, amd64 87 s, both producing a fully static
binary (no `INTERP`, no `NEEDED`) verified inside the image build.

Images remain **per architecture and published nowhere**. There is no multi-arch
manifest and no single tag serving both; build locally on the architecture you want.

## Upgrading

Nothing to migrate. Pull, rebuild, restart:

```sh
git fetch --tags && git checkout v0.1.1
packaging/install.sh            # add --user/--group if you set them before
```

The installer preserves an existing `brokers.yaml` and `rules.yaml`, including their
permissions, and seeds neither when they are already present.

## Unchanged limits

Everything in v0.1.0's limits still applies — MQTT 5 only, `throttle` + `queue`
trading delivery for freshness, best-effort loop detection, no authentication on the
HTTP endpoints, and the opt-in live suite running only under `MQTTX_REQUIRE_LIVE=1`.
See [CHANGELOG.md](../CHANGELOG.md) for the full list before deploying.
