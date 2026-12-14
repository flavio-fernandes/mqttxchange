#!/bin/sh
set -eu
# Retain + QoS 1 eliminates the subscribe/publish race on both brokers, even
# when the bridge is alive but has not received its SUBACK yet.
mosquitto_pub -h broker-a.invalid -t demo/hello -m hello -q 1 -r
message=$(mosquitto_sub -h broker-b.invalid -t bridged/demo/hello -C 1 -W 45 -v)
if [ "$message" != 'bridged/demo/hello edge:hello' ]; then
    printf 'demo: FAIL: unexpected delivery: %s\n' "$message" >&2
    exit 1
fi
printf '%s\ndemo: PASS (broker-a -> mqttxchange -> broker-b)\n' "$message"
