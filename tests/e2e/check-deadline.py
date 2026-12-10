#!/usr/bin/env python3
"""Driver deadline regression without brokers; real-stack cleanup is in check-harness.py."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--driver", type=Path, default=Path(__file__).with_name("driver.py"),
                        help="driver revision to test (supports before/after regression proof)")
    args = parser.parse_args()
    here = Path(__file__).resolve().parent
    with tempfile.TemporaryDirectory(prefix="mqttx-deadline-") as temporary:
        root = Path(temporary)
        for name in ("lib.py", "lib.sh", "run.sh"):
            shutil.copy2(here / name, root / name)
        shutil.copy2(args.driver, root / "driver.py")
        scenarios = root / "scenarios"
        scenarios.mkdir()
        # Deliberately no stack setup: fake prerequisites isolate driver control
        # flow. The separate integration control sends SIGALRM after real traffic.
        (scenarios / "T1_alarm.py").write_text(
            "import signal\n"
            "def run(s):\n"
            "    signal.raise_signal(signal.SIGALRM)\n")
        (scenarios / "T2_unreachable.py").write_text(
            "def run(s):\n"
            "    raise AssertionError('deadline did not stop the suite')\n")
        binary = root / "fake-binary"
        binary.write_text("#!/bin/sh\nprintf '%s\\n' '--metrics-listen'\n")
        binary.chmod(0o755)
        engine = root / "fake-engine"
        engine.write_text("#!/bin/sh\nexit 0\n")
        engine.chmod(0o755)
        artifacts = root / "artifacts"
        result = subprocess.run([str(root / "run.sh")],
                                env=dict(os.environ, CONTAINER_ENGINE=str(engine),
                                         MQTTX_BIN=str(binary), E2E_ARTIFACTS=str(artifacts)),
                                stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=10)
        print(result.stdout, end="")
        print(f"deadline exit: {result.returncode} (expected 124)")
        assert result.returncode == 124, result.stderr
        assert "e2e deadline: suite watchdog expired" in result.stdout
        assert "SCENARIO  RESULT  SECONDS" in result.stdout
        assert "T1        FAIL" in result.stdout
        assert not (artifacts / "T2").exists(), "suite continued after deadline"
        print("deadline regression: PASS; distinct exit, FAIL table, no subsequent scenario")


if __name__ == "__main__":
    sys.exit(main())
