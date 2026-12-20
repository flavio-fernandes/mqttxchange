#!/usr/bin/env python3
"""Driver clock/signal doubles; --live additionally proves real-traffic cleanup."""
import argparse
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile

from budgets import CI_TIMEOUT_MINUTES, PHASE_MINUTES
from lib import command, require, volume_inventory, wait_for


def fixture(driver, name, mode):
    here = Path(__file__).resolve().parent
    with tempfile.TemporaryDirectory(prefix="mqttx-deadline-") as temporary:
        root = Path(temporary)
        for filename in ("lib.py", "lib.sh", "run.sh", "budgets.py"):
            shutil.copy2(here / filename, root / filename)
        shutil.copy2(driver, root / "driver.py")
        scenarios = root / "scenarios"
        scenarios.mkdir()
        # Clock and prerequisites are explicit doubles, not integration evidence.
        # Prior ordinary cost proves cumulative accounting across scenarios.
        (scenarios / "T1_prior.py").write_text(
            "import time\ndef run(s):\n"
            "    now = time.monotonic()\n"
            "    time.monotonic = lambda: now + 450\n")
        advance = 241 if name == "T8b" else (271 if mode == "cleanup" else 28)
        body = ("import signal, time\ndef run(s):\n"
                "    now = time.monotonic()\n")
        if mode == "cleanup":
            body += ("    finish = s.finish\n    def cleanup():\n"
                     "        finish()\n"
                     f"        time.monotonic = lambda: now + {advance}\n"
                     "    s.finish = cleanup\n")
        else:
            body += f"    time.monotonic = lambda: now + {advance}\n"
            body += f"    signal.raise_signal(signal.{'SIGINT' if mode == 'interrupt' else 'SIGALRM'})\n"
        (scenarios / f"{name}_deadline.py").write_text(body)
        (scenarios / "T99_unreachable.py").write_text(
            "def run(s):\n    raise AssertionError('deadline did not stop the suite')\n")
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
        expected = 130 if mode == "interrupt" else 124
        assert result.returncode == expected, result.stderr
        assert not (artifacts / "T99").exists(), "suite continued after deadline"
        assert "cleanup: containers before=0 after=0; volumes before=0 after=0; PASS" in result.stdout
        if mode != "interrupt":
            phase = "T8b" if name == "T8b" else "ordinary"
            elapsed = advance if name == "T8b" else 450 + advance
            limit = PHASE_MINUTES[phase] * 60
            message = f"phase={phase} elapsed={elapsed:.2f}s budget={limit}s scenario={name}"
            assert message in result.stdout, f"missing deadline context: {message}"
            assert re.search(rf"^{name}\s+DEADLINE\s", result.stdout, re.M), result.stdout
            diagnostic = (artifacts / name / "failure.txt").read_text()
            assert message in diagnostic
            assert "not a scenario assertion failure" in diagnostic
            assert ("waiting=stack.finish/cleanup" if mode == "cleanup"
                    else f"waiting={name}_deadline.py:run:") in diagnostic
        print(f"deadline regression: PASS ({name}/{mode}; exit {expected}; no later scenario)")


def live(binary):
    """Send the alarm only after observing an actual MQTT delivery."""
    engine = os.environ.get("CONTAINER_ENGINE", "podman")
    here = Path(__file__).resolve().parent
    root = Path(tempfile.mkdtemp(prefix="mqttx-deadline-live-"))

    def inventory():
        return (set(command([engine, "ps", "-a", "--filter", "name=mqttx-e2e-",
                             "--format", "{{.Names}}"]).stdout.splitlines()), volume_inventory(engine))

    before = inventory()
    with (root / "driver.log").open("w") as log:
        child = subprocess.Popen([str(here / "run.sh"), "T3"],
                                 env=dict(os.environ, CONTAINER_ENGINE=engine,
                                          MQTTX_BIN=str(binary.resolve()), E2E_ARTIFACTS=str(root)),
                                 stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
        try:
            def delivered():
                require(child.poll() is None, "driver exited before live alarm control")
                path = root / "T3/B2.log"
                return path.exists() and "MSG:" in path.read_text()
            wait_for("real throttled delivery before SIGALRM", delivered, 30)
            child.send_signal(signal.SIGALRM)
            require(child.wait(timeout=30) == 124, "live deadline exit was not 124")
        finally:
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=30)
    output = (root / "driver.log").read_text()
    print(output, end="")
    require(inventory() == before, "live deadline leaked containers/volumes")
    require(len(list(root.glob("T3/*-b*.log"))) == 2, "deadline lost broker logs")
    require((root / "T3/mqttxchange.log").exists(), "deadline lost app log")
    require("scenario=T3" in output and re.search(r"^T3\s+DEADLINE\s", output, re.M),
            "live deadline lacks scenario attribution")
    require("waiting=" in (root / "T3/failure.txt").read_text(), "deadline diagnostic missing")
    print("deadline live: PASS (real traffic; exit 124; logs collected; no owned leaks)")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--driver", type=Path, default=Path(__file__).with_name("driver.py"))
    parser.add_argument("--live", type=Path, help="also check real traffic with this host binary")
    args = parser.parse_args()
    for name, mode in (("T13", "alarm"), ("T8b", "alarm"), ("T13", "cleanup"), ("T13", "interrupt")):
        fixture(args.driver, name, mode)
    workflow = Path(__file__).resolve().parents[2] / ".github/workflows/ci.yml"
    text = workflow.read_text()
    # Keep the exact gate and bind E2E's hosted timeout to the shared phase budgets.
    jobs = text.split("\njobs:\n", 1)[1]
    assert set(re.findall(r"^  ([\w-]+):$", jobs, re.MULTILINE)) == {
        "lint", "test", "msrv", "e2e-budget", "e2e", "image", "quickstart", "hygiene"}
    e2e_job = re.search(r"^  e2e:\n(.*?)(?=^  [\w-]+:|\Z)", jobs, re.MULTILINE | re.DOTALL)
    assert e2e_job is not None
    assert "    needs: e2e-budget\n" in e2e_job[1]
    assert "    timeout-minutes: ${{ fromJSON(needs.e2e-budget.outputs.minutes) }}\n" in e2e_job[1]
    assert "    runs-on: ubuntu-24.04\n" in e2e_job[1]
    assert 'MQTTX_BIN="$PWD/target/debug/mqttxchange" tests/e2e/run.sh' in e2e_job[1]
    assert "$(python3 tests/e2e/budgets.py)" in text
    emitted = subprocess.check_output([sys.executable, str(Path(__file__).with_name("budgets.py"))], text=True)
    assert int(emitted) == CI_TIMEOUT_MINUTES == 40
    print(f"deadline CI budget: PASS ({CI_TIMEOUT_MINUTES} minutes; shared E2E timeout; eight-job gate)")
    if args.live:
        live(args.live)


if __name__ == "__main__":
    main()
