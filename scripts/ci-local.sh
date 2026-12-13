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
# The same leak detector CI runs. It lived only in CI until 2026-12-13, when a tracked
# file tripped it after ci-local.sh had already passed: a worker could not have caught it.
hygiene() { python3 .github/scripts/test_hygiene.py; python3 .github/scripts/hygiene.py; }
e2e() { cargo test --locked --all-features --test mqtt_sessions -- --nocapture; }
case "$mode" in
    lint) lint ;;
    test) test_suite ;;
    secrets) secrets ;;
    e2e) e2e ;;
    hygiene) hygiene ;;
    all) lint; test_suite; secrets; hygiene; e2e ;;
    *) printf 'usage: scripts/ci-local.sh [lint|test|secrets|hygiene|e2e|all]\n' >&2; exit 2 ;;
esac
