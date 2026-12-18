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

The commands below need Linux, Bash, Python 3, and a Rust toolchain. `all` and `quickstart`
also require Docker daemon access and Docker Compose; the end-to-end suite supports
rootless Podman or Docker. No host MQTT clients, credentials, or LAN services are needed.
The quickstart uses the repository's Compose file. `tests/e2e/README.md` is the full
end-to-end harness reference.

1. Everything except the full end-to-end container suite — lint, unit and integration tests,
   secret and hygiene checks, harness self-checks, and the real Docker Compose quickstart:

   ```sh
   scripts/ci-local.sh all
   ```

   Run just the quickstart gate with `scripts/ci-local.sh quickstart`. It runs
   `docker compose build`, `docker compose up -d`, the existing demo/hardening/status
   verifier, and `docker compose down --volumes`. It checks the complete engine inventory
   for newly surviving containers or volumes, including anonymous volumes. Use an idle
   Docker daemon (concurrent unrelated creations fail that assertion) and a fresh project;
   `COMPOSE_PROJECT_NAME` selects an isolated project. Existing named project volumes
   cause a refusal, not deletion. The first musl build can take many minutes (25-minute
   build deadline); runtime checks have separate deadlines. Output is quiet by default,
   with full Bake/BuildKit and runtime evidence in `target/ci-local/quickstart.log`.
   CI runs this as a separate `quickstart` job, retaining the `image` job's direct
   `docker build` coverage. This is the detached build/start equivalent of the README's
   foreground command, not a replacement for it.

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
