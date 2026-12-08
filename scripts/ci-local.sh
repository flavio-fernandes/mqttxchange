#!/usr/bin/env bash
set -euo pipefail
mode=${1:-all}
trap 'rc=$?; if (( rc == 0 )); then printf "ci-local: PASS (%s)\n" "$mode"; else printf "ci-local: FAIL (%s, rc=%s)\n" "$mode" "$rc"; fi' EXIT
lint() {
    cargo fmt --all -- --check
    cargo clippy --locked --all-targets --all-features -- -D warnings
}
test_suite() { cargo test --locked --all-features; }
secrets() { cargo build --locked; scripts/check-secrets.sh; }
e2e() { cargo test --locked --all-features --test mqtt_sessions -- --nocapture; }
case "$mode" in
    lint) lint ;;
    test) test_suite ;;
    secrets) secrets ;;
    e2e) e2e ;;
    all) lint; test_suite; secrets; e2e ;;
    *) printf 'usage: scripts/ci-local.sh [lint|test|secrets|e2e|all]\n' >&2; exit 2 ;;
esac
