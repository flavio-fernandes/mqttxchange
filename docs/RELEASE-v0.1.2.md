# mqttxchange v0.1.2

A packaging and documentation release. No behaviour change in the bridge itself: the
routing, pacing, TLS and status code is identical to v0.1.0 and v0.1.1.

**If you tried to install v0.1.1 from source as an ordinary user, this is the release
that makes that work.**

## Fixed: `packaging/install.sh` could not complete a documented run

`DEPLOY.md` tells you to run the installer as the checkout's owner, with
noninteractive sudo available. Done that way it failed, three different ways, and all
three were invisible to the packaging test suite. They were found by running the
installer in a throwaway VM against real systemd 252, not in CI.

**`groupadd` and `useradd` were required by name.** Both live in `/usr/sbin`, which a
non-root `PATH` omits on Debian and its derivatives, so the run stopped at
`stage=prerequisites`:

```text
install: missing required command: groupadd
install: FAILED during prerequisites (exit 1); installation is NOT verified.
```

on a host that has `groupadd`. They are only ever invoked through `as_root`, where
sudo's `secure_path` finds them, so the check was testing the wrong `PATH` entirely.
`packaging/uninstall.sh` had the same defect for `userdel` and `groupdel`, behind
`--remove-user`.

**Re-running did not preserve your configuration.** The configuration directory is
`0750 root:<group>` and the invoking user is in neither, so the installer's
unprivileged existence test reported live YAML as absent, took the seeding branch, and
the privileged link then failed:

```text
ln: failed to create hard link '/etc/mqttxchange/brokers.yaml': File exists
install: FAILED during configuration (exit 1)
```

That broke the documented promise that re-running preserves operator YAML. The test
now runs with the same privilege as every other access to that tree, and deliberately
not through `run()`, so `--dry-run` predicts what a real run would do.

**No build tool was ever checked**, although `--dry-run` printed that it required
them. The TLS backend compiles C and assembly, so a machine carrying only a Rust
toolchain reached `stage=build` and died inside cargo with a cmake or cc error that
named no package. The installer now names it:

```text
install: missing cmake; on Debian/Ubuntu: apt-get install cmake
```

### Why the test suite passed over all three

`packaging/test-install.py` runs as root with `/usr/sbin` injected into `PATH`, so the
unprivileged path operators are told to use is unreachable by construction. Thirty-two
tests passed over an installer that could not finish. `CONTRIBUTING.md` now says so
where contributors will read it, and the two `PATH`-shaped defects each gained a
regression test that asserts its own precondition before asserting the fix, so neither
can pass vacuously.

## Added: build the binary in a container, with no Rust toolchain

The README's install path previously assumed you would install a stable Rust
toolchain, a C compiler and CMake. It now also documents building inside a throwaway
container and copying the binary out, which needs only `podman` or `docker`.

The extracted binary is the better one to carry elsewhere: statically linked against
musl (`static-pie linked` — no interpreter, no shared libraries), so it does not care
about the target's glibc, and built with `--features http-metrics`, so the optional
HTTP health, readiness and Prometheus endpoints are compiled in.

The section is explicit that removing the container and the tagged image still leaves
the build stage and the base images behind — about 4 GB — and names the prune command,
rather than implying the engine is left clean.

## Fixed: the README said the image targets x86-64

Native `linux/arm64` images arrived in v0.1.1 and `DEPLOY.md` was corrected then, but
the README was missed, so the most-read file in the repository contradicted the
release it shipped with. The README also had no install path at all: it showed
`mqttxchange explain …` without ever saying how that binary reached `PATH`. There are
no prebuilt binaries and no published crate, so it now says to build from source and
names the prerequisites.

## Also in this release

- CI no longer runs the whole nine-job gate twice for every pull request. `on: push:`
  had no branch filter, so each push to a PR branch started a duplicate run that the
  concurrency group could not collapse. `main` and `v*` tags keep their own run.
- The four Dependabot advisories against `rustls-webpki` 0.102.8 were re-verified
  against the published sources and dismissed as `not_used`. That is the copy
  `rumqttc` carries for its `Error::WebPki` variant alone; the active verifier is
  `rustls-webpki` 0.103.17, at or beyond every patched version. No dependency moved.
- `CONFIGURATION.md`'s contributor-verification list, cited by `MQTT-SESSIONS.md` as
  the authority for what `scripts/ci-local.sh all` runs, had omitted its packaging and
  quickstart steps and so implied a toolchain-only run.
- The `e2e` runner pin is explained by scope rather than a blanket claim about Ubuntu
  26.04, which `ubuntu-latest` already is on the Docker-based jobs that pass there.

## Known limitations

Unchanged from [v0.1.1](RELEASE-v0.1.1.md) and
[v0.1.0](RELEASE-v0.1.0.md); see the [changelog](../CHANGELOG.md) for the full list.
Two worth repeating here:

- The supplied container build targets amd64 and arm64 **natively, one architecture
  per build**, and publishes no image to a registry. Build it locally.
- Nothing yet runs `packaging/install.sh` against real systemd as part of CI. The
  Vagrant battery does not cover it either, which is why the three defects above
  reached a release. The configuration-preserve defect in particular has no
  container-suite regression test: a faithful one needs an unprivileged user with
  sudo inside a suite that requires `EUID 0` by design.

Start with the [README quickstart](../README.md#quickstart-watch-a-message-cross-two-brokers).
