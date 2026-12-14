#!/usr/bin/env python3
"""Executable timing specification (DESIGN §4.2), shared by driver and CI."""

# Scenario execution includes setup and cleanup; these phases cannot borrow time.
PHASE_MINUTES = {"ordinary": 12, "T8b": 4}
PHASE_SECONDS = {name: minutes * 60 for name, minutes in PHASE_MINUTES.items()}
# Hosted job headroom does NOT relax the harness deadlines: allow twice the
# scenario budget plus eight minutes for toolchain/build/pull/upload overhead.
HOSTED_MULTIPLIER = 2
HOSTED_OVERHEAD_MINUTES = 8
CI_TIMEOUT_MINUTES = sum(PHASE_MINUTES.values()) * HOSTED_MULTIPLIER + HOSTED_OVERHEAD_MINUTES

if __name__ == "__main__":
    print(CI_TIMEOUT_MINUTES)
