#!/usr/bin/env bash
# Run the compiled live tests on a container host, not inside a toolchain container.
set -euo pipefail
run() {
    local name=$1
    shift
    for test_binary in target/debug/deps/"$name"-* target/debug/build/mqttxchange/*/out/"$name"-*; do
        if [[ -x "$test_binary" && "$test_binary" != *.d ]]; then
            MQTTX_REQUIRE_LIVE=1 "$test_binary" "$@" --nocapture --test-threads 1
            return
        fi
    done
    printf 'live-smoke: build tests with scripts/ci-local.sh all first\n' >&2
    exit 1
}
run mqtt_sessions --exact live_two_brokers
run tls_live
