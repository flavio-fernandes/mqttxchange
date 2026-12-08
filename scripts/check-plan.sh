#!/usr/bin/env bash
# Reproducible offline CLI proof: uses only placeholder endpoints, never a broker.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
bin=$(realpath "${1:-$root/target/debug/mqttxchange}")
"$bin" --brokers "$root/examples/brokers.example.yaml" --rules "$root/examples/rules.example.yaml" --print-plan --client-id-prefix review --log-level off
work=$(mktemp -d)
trap 'rm -f "$work/brokers.yaml" "$work/rules.yaml" "$work/result"; rmdir "$work"' EXIT
cd "$work"
printf '%s\n' 'brokers:' '  - name: edge' '    host: broker-a.invalid' '  - name: alias' '    host: BROKER-A.INVALID' > brokers.yaml
printf '%s\n' 'rules:' '  - in: edge' '    out: alias' '    topic: "#"' > rules.yaml
reject() {
    set +e
    "$bin" --check --client-id-prefix review --log-level warn > result 2>&1
    rc=$?
    set -e
    cat result
    printf 'exit=%s\n' "$rc"
    test "$rc" -eq 1
    grep -Fq "$1" result
}
printf 'LOOP REJECTION:\n'
reject 'immediate self-loop'
printf 'ALLOW LOOPS:\n'
"$bin" --check --allow-loops --client-id-prefix review --log-level warn > result 2>&1
cat result
printf 'exit=0\n'
grep -Fq 'LOOP PROTECTION DISABLED' result
printf '%s\n' '    topic_prefix: site/' >> rules.yaml
printf 'GROWING LOOP REJECTION:\n'
reject 'growing # cycle'
printf 'check-plan: PASS (example plan; self-loop rejection/bypass; growing-loop rejection)\n'
