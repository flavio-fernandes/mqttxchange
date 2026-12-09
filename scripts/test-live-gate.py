#!/usr/bin/env python3
"""Exercise compiled live tests with a fake engine; never start real containers.

Run after cargo test --no-run, passing the target directory if not `target`.
The fake engine advertises availability but refuses every container action.
"""
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def main():
    target = Path(sys.argv[1] if len(sys.argv) > 1 else "target").resolve()
    cases = (("mqtt_sessions", "live_two_brokers"),
             ("tls_live", "server_tls_message_survives_the_hop"))
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        log = root / "probes"
        for engine in ("podman", "docker"):
            stub = root / engine
            stub.write_text('#!/bin/sh\nprintf "%s\\n" "$1" >> "$MQTTX_PROBE_LOG"\n'
                            '[ "$1" = info ]\n')
            stub.chmod(0o755)
        for suite, test in cases:
            candidates = list((target / "debug/deps").glob(suite + "-*"))
            candidates += list((target / "debug/build/mqttxchange").glob("*/out/" + suite + "-*"))
            binaries = [p for p in candidates
                        if p.is_file() and os.access(p, os.X_OK) and p.suffix != ".d"]
            if len(binaries) != 1:
                raise AssertionError(f"expected one {suite} binary, found {len(binaries)}")
            for setting in (None, "0", "1"):
                log.unlink(missing_ok=True)
                env = dict(os.environ, PATH=directory, MQTTX_PROBE_LOG=str(log))
                env.pop("MQTTX_REQUIRE_LIVE", None)
                if setting is not None:
                    env["MQTTX_REQUIRE_LIVE"] = setting
                result = subprocess.run([str(binaries[0]), "--exact", test, "--nocapture"],
                                        env=env, text=True, capture_output=True, timeout=30)
                probed = log.exists()
                if setting == "1":
                    assert result.returncode != 0 and probed, result.stdout + result.stderr
                else:
                    if result.returncode != 0 or probed or "MQTTX_REQUIRE_LIVE=1 not set" not in result.stdout:
                        print(f"live-gate: FAIL {suite} setting={setting!r} rc={result.returncode} engine_probed={probed}")
                        return 1
                print(f"live-gate: PASS {suite} setting={setting!r} rc={result.returncode} engine_probed={probed}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
