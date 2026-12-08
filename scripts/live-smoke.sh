#!/usr/bin/env bash
# Run the compiled test on a container host, not inside a toolchain container.
set -euo pipefail
for test_binary in target/debug/deps/mqtt_sessions-* target/debug/build/mqttxchange/*/out/mqtt_sessions-*; do
    if [[ -x "$test_binary" && "$test_binary" != *.d ]]; then
        MQTTX_REQUIRE_LIVE=1 "$test_binary" --exact live_two_brokers --nocapture
        exit
    fi
done
printf 'live-smoke: build tests with scripts/ci-local.sh all first\n' >&2
exit 1
