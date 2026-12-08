#!/usr/bin/env bash
# Demonstrate the CLI exit-code contract without brokers or credentials.
set -euo pipefail
cargo run --locked -q -- --brokers examples/brokers.example.yaml --rules examples/rules.example.yaml --check
printf 'rc=0\n'
bad=$(mktemp)
trap 'rm -f "$bad"' EXIT
printf '%s\n' 'brokers:' '  - name: edge' '    host: broker-a.invalid' '    port: 0' > "$bad"
set +e
cargo run --locked -q -- --brokers "$bad" --rules examples/rules.example.yaml --check
rc=$?
set -e
printf 'bad-config rc=%s\n' "$rc"
test "$rc" -eq 1
