# Contributing

Thanks for looking. The project is in early development, so the most useful contributions right
now are **issues**: a bridging scenario that the config shape can't express, a confusing error
message, or a platform you'd want this to run on.

## Before you open a pull request

Open an issue first if the change is more than a typo. `main` is moving quickly toward v0.1.0 and
some areas are actively being written, so a heads-up saves us both a rebase.

## The bar for code

Everything here is enforced by CI, so you'll see it fail if you skip it:

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets --all-features -- -D warnings`
- `cargo test --locked --all-features`
- `#![forbid(unsafe_code)]` — there is no `unsafe` in this project, and there won't be
- no `.unwrap()` or `.expect()` in `src/` outside startup code; return a typed error instead
- an error message must be enough to fix the problem without reading the source: name the file,
  the line, and what was expected
- a bug fix comes with a regression test that **fails before** the fix and **passes after**
- a new flag, config field, log line or counter lands with its documentation in the same commit

## Running the tests

The commands below need Linux, Bash, Python 3, and rootless Podman or Docker. No host MQTT
clients, compose files, credentials, or LAN services are involved. `tests/e2e/README.md` is
the full harness reference.

1. Everything except the container suite — lint, unit and integration tests, the secret and
   hygiene checks, and the harness self-checks against test doubles:

   ```sh
   scripts/ci-local.sh all
   ```

2. The container end-to-end suite — builds the image, discovers and runs every scenario:

   ```sh
   tests/e2e/run.sh
   ```

3. The fast path while iterating — reuse a host binary instead of building the image. The
   `http-metrics` feature is mandatory, not a skip condition:

   ```sh
   cargo build --locked --features http-metrics
   MQTTX_BIN="$PWD/target/debug/mqttxchange" tests/e2e/run.sh
   ```

   A single scenario, or keeping the failed stack for inspection:

   ```sh
   MQTTX_BIN="$PWD/target/debug/mqttxchange" tests/e2e/run.sh T3
   MQTTX_BIN="$PWD/target/debug/mqttxchange" tests/e2e/run.sh --keep T2
   ```

## What never goes in a commit

No real hostnames, no private IP addresses, no credentials, no certificates — not even test ones.
Examples use `*.invalid` names, `198.51.100.0/24` and `2001:db8::/32`, and anything secret is
referenced as `${SOME_VAR}` or `file:/path`. Test keys and passwords are generated at run time.

## License

By contributing you agree your work is licensed under the MIT license (see `LICENSE`).
