#!/usr/bin/env bash
# Follow this service only; extra journalctl filters may be supplied by the caller.
set -euo pipefail
if (( EUID == 0 )); then
    exec journalctl --unit=mqttxchange.service --follow --lines=100 "$@"
else
    exec sudo -n journalctl --unit=mqttxchange.service --follow --lines=100 "$@"
fi
