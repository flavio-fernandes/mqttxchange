#!/usr/bin/env python3
"""Red/green event-matcher and real anonymous-volume teardown regressions."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import tempfile
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

from lib import DEFAULT_BROKER_IMAGE, command, require, volume_inventory


def load(path):
    spec = importlib.util.spec_from_file_location("candidate", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def warnings(path):
    module = load(path)
    event = ("suspected loop; recently published topic received on the same session; "
             "legitimate mirrors can trigger this warning, forwarding unchanged")
    good = "2026-01-01T00:00:00Z  WARN mqttxchange::route::router: " + event + ' session=B1/shared topic="loop/seed"'
    decoys = ["INFO mqttxchange: counters SessionStats { suspected_loop: 0 }",
              "WARN mqttxchange: unrelated counter snapshot suspected_loop: 0",
              'WARN mqttxchange::route::router: unrelated event topic="suspected loop"',
              good.replace(" WARN ", " INFO ")]
    require(module.loop_warnings("\n".join([*decoys, good])) == [good],
            "warning matcher counted a counter snapshot, wrong event, or wrong level")
    print("warning event/level regression: PASS", flush=True)


def cleanup(path):
    module = load(path)
    engine = os.environ.get("CONTAINER_ENGINE", "podman")
    image = os.environ.get("MQTTX_MOSQUITTO_IMAGE", DEFAULT_BROKER_IMAGE)
    before = volume_inventory(engine)
    with tempfile.TemporaryDirectory(prefix="mqttx-cleanup-") as temporary:
        stack = module.Stack(Path(temporary), engine, None, "", image)
        owned = set()
        try:
            # This image declares anonymous volumes; no broker/startup dependency.
            stack.add_container(stack.client, "--entrypoint", "tail", image, "-f", "/dev/null")
            inspection = json.loads(command([engine, "inspect", stack.client]).stdout)[0]
            owned = {m["Name"] for m in inspection["Mounts"] if m["Type"] == "volume"}
            require(owned, "regression fixture did not create anonymous volumes")
            stack.finish()
            survivors = volume_inventory(engine).intersection(owned)
            require(not survivors, f"anonymous volume leak: {len(survivors)} remain after container removal")
            require(volume_inventory(engine) == before, "teardown changed unrelated volume inventory")
            print(f"anonymous volume regression: PASS ({len(owned)} created, 0 remain)", flush=True)
        finally:
            # Negative control cleanup removes only names inspected on OUR container.
            command([engine, "rm", "-f", "-v", stack.client], check=False)
            for name in volume_inventory(engine).intersection(owned):
                command([engine, "volume", "rm", name])


def contracts(path):
    module = load(path)
    require(module.PREFIX.endswith("/") and len(module.PREFIX.encode()) == 4096,
            "growing prefix must be legal and add exactly 4096 bytes")
    report = dict(schema=1, complete=True, rules=[], sessions=[])
    socket = MagicMock()
    socket.recv.side_effect = [json.dumps(report).encode(), b""]
    with patch.object(module.socket, "socket") as factory:
        factory.return_value.__enter__.return_value = socket
        actual, _ = module.socket_status(SimpleNamespace(directory=Path("/fixture")))
    require(actual == report, "raw socket report changed")
    socket.sendall.assert_called_once_with(b"status\n")
    print("loop fixture contracts: PASS (4096-byte legal prefix; raw socket Report)", flush=True)


def budgets(path):
    module = load(path)
    budget = module.Budgets()
    require(budget.allowance("T1") == 12 * 60, "ordinary budget differs from specification")
    require(budget.allowance("T8b") == 4 * 60, "soak budget differs from specification")
    budget.charge("T1", budget.allowance("T1") - 70)
    require(budget.allowance("T2") == 70, "ordinary time is not cumulative")
    budget.charge("T8b", budget.allowance("T8b") - 1)
    require(budget.allowance("T9") == 70, "soak consumed ordinary budget")
    require(budget.allowance("T8b") == 1, "soak budget was not charged")
    budget.charge("T14", 70)
    try:
        budget.allowance("T14")
    except module.SuiteDeadline:
        pass
    else:
        raise AssertionError("ordinary overrun passed")
    require(budget.allowance("T8b") == 1, "ordinary exhausted soak budget")
    budget.charge("T8b", 1)
    try:
        budget.allowance("T8b")
    except module.SuiteDeadline:
        pass
    else:
        raise AssertionError("soak overrun passed")
    print("independent ordinary/soak budgets: PASS (720s/240s; no borrowing)", flush=True)


def ports(path):
    module = load(path)
    listening = set()

    class FixtureStack(module.Stack):
        # Test doubles model bind(0) returning the first currently free port.
        # Closed discovery sockets do not reserve it; started brokers do.
        def add_container(self, name, *args):
            listening.update(self.ports.values())

        def start_app(self):
            require(self.http_port not in listening,
                    "HTTP port reused by a broker before app startup")

        def http(self, path):
            return 200, ""

        def wait_subscriptions(self, rules, policies):
            pass

    def allocate(host="127.0.0.1"):
        return next(port for port in range(41000, 41010) if port not in listening)

    with tempfile.TemporaryDirectory(prefix="mqttx-ports-") as temporary:
        with patch.object(module, "free_port", side_effect=allocate), \
                patch.object(module, "command", return_value=SimpleNamespace(returncode=0)):
            stack = FixtureStack(Path(temporary), "fake-engine", "fake-binary", "", "fake-image")
            stack.setup(5, module.chain(5))
            require(len(listening) == 5, "fixture did not start five distinct brokers")
    print("HTTP allocation after broker listeners: PASS (deterministic port reuse)", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=("warnings", "cleanup", "contracts", "budgets", "ports"))
    parser.add_argument("--module", type=Path)
    args = parser.parse_args()
    default = (Path(__file__).parent / "scenarios/T8b_nasty_loop.py" if args.kind == "contracts"
               else Path(__file__).with_name("lib.py"))
    if args.kind == "budgets":
        default = Path(__file__).with_name("driver.py")
    {"warnings": warnings, "cleanup": cleanup, "contracts": contracts,
     "budgets": budgets, "ports": ports}[args.kind](args.module or default)


if __name__ == "__main__":
    main()
