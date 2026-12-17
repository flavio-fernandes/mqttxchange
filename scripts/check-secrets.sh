#!/usr/bin/env bash
# Offline documentation proof. Generates disposable values; never prints them.
set -euo pipefail
bin=$(realpath "${1:-target/debug/mqttxchange}")
work=$(mktemp -d)
trap 'rm -f "$work/cloud.pw" "$work/brokers.yaml" "$work/rules.yaml" "$work/good.out" "$work/bad.out" "$work/input.txt" "$work/dry.out" "$work/probe.out"; rmdir "$work"' EXIT
cd "$work"
MQTTX_CLOUD_PW=$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')
MQTTX_HUB_USER=$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')
export MQTTX_HUB_USER
# CONFIGURATION.md's three commands, with a relative path in this private scratch directory.
install -m 600 /dev/null cloud.pw
(umask 077; printf '%s\n' "$MQTTX_CLOUD_PW" > cloud.pw)
chmod 600 cloud.pw && chown "$(id -u):$(id -g)" cloud.pw
printf '%s\n' 'brokers:' '  - name: cloud' '    host: broker-a.invalid' '    username: ${MQTTX_HUB_USER}' '    password: file:cloud.pw' > brokers.yaml
printf '%s\n' 'rules: []' > rules.yaml
check() { "$bin" --brokers brokers.yaml --rules rules.yaml --check --log-level off; }
assert_redacted() {
    if grep -Fq -e "$MQTTX_CLOUD_PW" -e "$MQTTX_HUB_USER" "$1"; then
        printf 'FAIL: credential appeared in output (output withheld)\n' >&2
        exit 1
    fi
}
check > good.out 2>&1
assert_redacted good.out
printf '%s\n' '$ mqttxchange --brokers brokers.yaml --rules rules.yaml --check --log-level off'
cat good.out
printf 'exit=0\n'
grep -Fxq 'brokers.yaml:3:11: brokers[0].host: literal' good.out
grep -Fxq 'brokers.yaml:4:15: brokers[0].username: env:MQTTX_HUB_USER' good.out
grep -Fxq 'brokers.yaml:5:15: brokers[0].password: file:cloud.pw' good.out
chmod 644 cloud.pw
set +e
check > bad.out 2>&1
rc=$?
set -e
assert_redacted bad.out
printf '%s\n' '$ chmod 644 cloud.pw' '$ mqttxchange --brokers brokers.yaml --rules rules.yaml --check --log-level off'
cat bad.out
printf 'exit=%s\n' "$rc"
test "$rc" -eq 1
grep -Fxq 'error: brokers.yaml:5:15: brokers[0].password: credential file: requires mode 0600 or 0400 and ownership by the running user (source: file:cloud.pw)' bad.out
printf 'check-secrets: PASS (0600 accepted; 0644 rejected; credential values absent)\n'
# The offline dry runs must not print a credential either, in any format or log level.
chmod 600 cloud.pw
printf '%s\n' 'brokers:' '  - name: cloud' '    host: broker-a.invalid' '    username: ${MQTTX_HUB_USER}' \
    '    password: file:cloud.pw' '  - name: local' '    host: broker-b.invalid' '    throttle: 1/1s' \
    '    queue: 2' > brokers.yaml
printf '%s\n' 'rules:' '  - in: cloud' '    out: local' '    topic: home/#' "    prefix: 'p:'" > rules.yaml
printf '%s\n' '@0 home/a 1' '@0 home/a 2' '@0 home/a 3' '+1s home/b "" retain' 'office/x 4' > input.txt
for format in text json; do
    for args in "explain --topic home/a --payload x" "explain --topic home/a --retain" "simulate --input input.txt"; do
        # shellcheck disable=SC2086 # word splitting of args is intended
        "$bin" --brokers brokers.yaml --rules rules.yaml --log-level trace $args --format "$format" > dry.out 2>&1
        test -s dry.out
        assert_redacted dry.out
    done
done
printf 'check-secrets: PASS (explain and simulate, text and json, trace logging; credential values absent)\n'
# --probe really sends the credentials, so its report and trace logging must not echo them.
printf '%s\n' 'brokers:' '  - name: cloud' '    host: 127.0.0.1' '    port: 9' '    username: ${MQTTX_HUB_USER}' \
    '    password: file:cloud.pw' > brokers.yaml
printf '%s\n' 'rules: []' > rules.yaml
set +e
"$bin" --brokers brokers.yaml --rules rules.yaml --log-level trace --probe > probe.out 2>&1
rc=$?
set -e
assert_redacted probe.out
test "$rc" -eq 1
grep -Eq '^probe broker=cloud endpoint=127\.0\.0\.1:9 result=(unreachable|timeout) latency_ms=[0-9]+$' probe.out
grep -Fxq 'probe: 0/1 brokers reachable' probe.out
printf 'check-secrets: PASS (--probe at trace: classified, exit 1, credential values absent)\n'
