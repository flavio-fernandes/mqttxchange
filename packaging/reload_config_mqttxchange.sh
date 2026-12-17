#!/usr/bin/env bash
# Request SIGHUP, not a restart. Check the journal for acceptance/rejection.
set -euo pipefail
if (( $# != 0 )); then
    printf 'usage: %s\n' "$0" >&2
    exit 2
fi
if (( EUID == 0 )); then
    systemctl reload mqttxchange.service
else
    sudo -n systemctl reload mqttxchange.service
fi
printf 'SIGHUP sent; confirm "configuration reloaded" in the journal (rejection retains old config).\n'
