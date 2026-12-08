#!/usr/bin/env bash
set -euo pipefail
mode=${1:-all}
trap 'rc=$?; if (( rc == 0 )); then printf "ci-local: PASS (%s)\n" "$mode"; else printf "ci-local: FAIL (%s, rc=%s)\n" "$mode" "$rc"; fi' EXIT
lint() {
    cargo fmt --all -- --check
    cargo clippy --locked --all-targets --all-features -- -D warnings
}
test_suite() { cargo test --locked --all-features; }
e2e() { printf 'e2e: no tests yet\n'; }
case "$mode" in
    lint) lint ;;
    test) test_suite ;;
    e2e) e2e ;;
    all) lint; test_suite; e2e ;;
    *) printf 'usage: scripts/ci-local.sh [lint|test|e2e|all]\n' >&2; exit 2 ;;
esac
