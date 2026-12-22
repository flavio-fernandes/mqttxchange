## What this changes, and why

<!-- One or two sentences. Link the issue if there is one. -->

## Checklist

- [ ] `cargo fmt --all -- --check` clean
- [ ] `cargo clippy --locked --all-targets --all-features -- -D warnings` clean
- [ ] `cargo test --locked --all-features` green
- [ ] No `unsafe`, and no `.unwrap()`/`.expect()` in `src/` outside startup code
- [ ] Error messages name the file, the line and what was expected
- [ ] A bug fix includes a test that fails before the change and passes after (say so below)
- [ ] New flags, config fields, log lines and counters are documented in the same commit
- [ ] No real hostnames, private addresses, credentials or certificates anywhere in the diff

## Evidence

<!-- Paste the actual command output, not a description of it. -->
